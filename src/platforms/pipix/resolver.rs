//! Network orchestration for public Pipix posts.

use std::time::Duration;

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, ACCEPT_LANGUAGE, LOCATION, USER_AGENT},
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
    share::{ShareTarget, extract_share_url, is_page_host, landing_item_url, normalize_share_url},
};

const RESOLVE_TIMEOUT: Duration = DEFAULT_RESOLVE_TIMEOUT;
const MAX_HTML_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

#[derive(Clone)]
pub struct PipixResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
}

impl std::fmt::Debug for PipixResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PipixResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .finish_non_exhaustive()
    }
}

impl PipixResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Pipix),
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
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Pipix),
        )
        .await
    }

    async fn resolve_normalized(&self, target: ShareTarget) -> Result<ResolvedPost> {
        let start = match target {
            ShareTarget::Item { canonical_url, .. } => canonical_url,
            ShareTarget::Short { url } => url,
        };
        let (html, canonical_url, post_id) = self.fetch_page(start).await?;
        build_post(&html, canonical_url, post_id)
    }

    /// Follows short links on the reviewed host and requires the final response
    /// to be an explicit `/ppx/item/<id>` page. Short links land on the
    /// client-rendered `/item/<id>` page, which carries no `RENDER_DATA`, so
    /// that page is replaced by its `/ppx/item/<id>` counterpart instead of
    /// being read.
    async fn fetch_page(&self, start: Url) -> Result<(String, Url, String)> {
        let mut current = start;
        for redirects in 0..=MAX_REDIRECTS {
            let response = self
                .client
                .get(current.clone())
                .header(
                    ACCEPT,
                    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                )
                .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
                .header(USER_AGENT, USER_AGENT_VALUE)
                .send()
                .await
                .map_err(|error| {
                    map_network_error(
                        &error,
                        &crate::platforms::util::err_request_timeout(crate::PlatformId::Pipix),
                        &crate::platforms::util::err_connect_failed(crate::PlatformId::Pipix),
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
            // The landing page is swapped like a redirect hop, under the same
            // request budget. Its URL is rebuilt from the validated item id, so
            // the request stays on the reviewed page host.
            if let Some(canonical_url) = landing_item_url(&current) {
                if redirects == MAX_REDIRECTS {
                    return Err(Error::UpstreamChanged);
                }
                current = canonical_url;
                continue;
            }
            let Some((post_id, canonical_url)) = item_identity(&current) else {
                return Err(Error::UpstreamChanged);
            };
            let bytes = read_body_limited(response, MAX_HTML_BYTES, |error| {
                map_network_error(
                    error,
                    &crate::platforms::util::err_request_timeout(crate::PlatformId::Pipix),
                    &crate::platforms::util::err_connect_failed(crate::PlatformId::Pipix),
                )
            })
            .await?;
            let html = String::from_utf8(bytes).map_err(|_| Error::UpstreamChanged)?;
            return Ok((html, canonical_url, post_id));
        }
        Err(Error::UpstreamChanged)
    }
}

impl PlatformResolver for PipixResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        PipixResolver::resolve_url(self, url).await
    }
}

/// Redirects may only stay on the reviewed Pipix page host.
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

pub(super) fn item_identity(url: &Url) -> Option<(String, Url)> {
    match normalize_share_url(url).ok()? {
        ShareTarget::Item {
            post_id,
            canonical_url,
        } => Some((post_id, canonical_url)),
        ShareTarget::Short { .. } => None,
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
