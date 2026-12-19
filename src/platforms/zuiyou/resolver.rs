//! Network orchestration for public Zuiyou posts.

use std::time::Duration;

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, CONTENT_TYPE, LOCATION, REFERER, USER_AGENT},
};
use url::Url;

use crate::{
    Error, ResolvedPost, Result,
    platforms::{
        PlatformResolver, PlatformSpec,
        util::{
            DEFAULT_RESOLVE_TIMEOUT, ResolverOptions, map_network_error, read_body_limited,
            resolve_with_timeout, resolver_http_client_with_proxy,
        },
    },
    url::strip_fragment,
};

use super::{
    SPEC,
    hosts::USER_AGENT_VALUE,
    parse::build_post,
    share::{ShareTarget, extract_share_url, is_page_host, normalize_share_url},
};

const RESOLVE_TIMEOUT: Duration = DEFAULT_RESOLVE_TIMEOUT;
const API_URL: &str = "https://share.xiaochuankeji.cn/planck/share/post/detail_h5";
const PAGE_REFERER: &str = "https://share.xiaochuankeji.cn/";
const MAX_HTML_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

#[derive(Clone)]
pub struct ZuiyouResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
}

impl std::fmt::Debug for ZuiyouResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ZuiyouResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .finish_non_exhaustive()
    }
}

impl ZuiyouResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Zuiyou),
        )?;
        Ok(Self {
            client,
            timeout,
            proxy: options.proxy,
        })
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        let target = normalize_share_url(url)?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(target),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Zuiyou),
        )
        .await
    }

    async fn resolve_normalized(&self, target: ShareTarget) -> Result<ResolvedPost> {
        let (pid, canonical_url) = match target {
            ShareTarget::Post { pid, canonical_url } => (pid, canonical_url),
            ShareTarget::Short { url } => self.expand_short(url).await?,
        };
        let payload = self.fetch_post_data(&pid).await?;
        build_post(&payload, canonical_url, pid)
    }

    /// Follows short links on the reviewed host and requires the final page to
    /// carry a numeric pid (see [`short_landing`]).
    async fn expand_short(&self, start: Url) -> Result<(String, Url)> {
        let mut current = start.clone();
        for redirects in 0..=MAX_REDIRECTS {
            let response = self
                .client
                .get(current.clone())
                .header(
                    ACCEPT,
                    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                )
                .header(USER_AGENT, USER_AGENT_VALUE)
                .send()
                .await
                .map_err(|error| {
                    map_network_error(
                        &error,
                        &crate::platforms::util::err_request_timeout(crate::PlatformId::Zuiyou),
                        &crate::platforms::util::err_connect_failed(crate::PlatformId::Zuiyou),
                    )
                })?;

            if response.status().is_redirection() {
                if redirects == MAX_REDIRECTS {
                    return Err(Error::UpstreamChanged);
                }
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or(Error::UpstreamChanged)?;
                let next = current.join(location).map_err(|_| Error::UpstreamChanged)?;
                current = validate_redirect(next)?;
                continue;
            }

            map_status(response.status())?;
            return short_landing(&start, &current);
        }
        Err(Error::UpstreamChanged)
    }

    async fn fetch_post_data(&self, pid: &str) -> Result<Vec<u8>> {
        let pid = pid.parse::<u64>().map_err(|_| Error::UpstreamChanged)?;
        let response = self
            .client
            .post(API_URL)
            .header(ACCEPT, "application/json, text/plain, */*")
            .header(CONTENT_TYPE, "application/json")
            .header(REFERER, PAGE_REFERER)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .json(&serde_json::json!({ "pid": pid }))
            .send()
            .await
            .map_err(|error| {
                map_network_error(
                    &error,
                    &crate::platforms::util::err_request_timeout(crate::PlatformId::Zuiyou),
                    &crate::platforms::util::err_connect_failed(crate::PlatformId::Zuiyou),
                )
            })?;

        map_status(response.status())?;
        read_body_limited(response, MAX_HTML_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_request_timeout(crate::PlatformId::Zuiyou),
                &crate::platforms::util::err_connect_failed(crate::PlatformId::Zuiyou),
            )
        })
        .await
    }
}

impl PlatformResolver for ZuiyouResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        ZuiyouResolver::resolve_url(self, url).await
    }
}

/// Redirects may only stay on the reviewed share or short-link hosts.
pub(super) fn validate_redirect(mut url: Url) -> Result<Url> {
    if url.scheme() == "http" {
        url.set_scheme("https")
            .map_err(|_| Error::UpstreamChanged)?;
    }
    if !is_page_host(&url) {
        return Err(Error::UpstreamChanged);
    }
    Ok(strip_fragment(&url))
}

/// Resolves the page a short link ended on. Upstream answers an unknown code
/// with a redirect to a page that carries no pid, which is a missing post. A
/// short link that does not redirect at all is an upstream change instead.
pub(super) fn short_landing(start: &Url, current: &Url) -> Result<(String, Url)> {
    match normalize_share_url(current).ok() {
        Some(ShareTarget::Post { pid, canonical_url }) => Ok((pid, canonical_url)),
        _ if current == start => Err(Error::UpstreamChanged),
        _ => Err(Error::NotFound),
    }
}

pub(super) fn map_status(status: StatusCode) -> Result<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        status if status.is_redirection() => Err(Error::UpstreamChanged),
        status => Err(crate::platforms::util::err_upstream_http(status.as_u16())),
    }
}
