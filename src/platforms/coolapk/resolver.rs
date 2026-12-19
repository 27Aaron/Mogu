//! Network orchestration for public Coolapk posts.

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
    share::{NormalizedShareUrl, extract_request_url, is_article_host, normalize_share_url},
};

const RESOLVE_TIMEOUT: Duration = DEFAULT_RESOLVE_TIMEOUT;
const MAX_HTML_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

#[derive(Clone)]
pub struct CoolapkResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
}

impl std::fmt::Debug for CoolapkResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CoolapkResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .finish_non_exhaustive()
    }
}

impl CoolapkResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Coolapk),
        )?;
        Ok(Self {
            client,
            timeout,
            proxy: options.proxy,
        })
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_request_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        let normalized = normalize_share_url(url)?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(normalized),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Coolapk),
        )
        .await
    }

    async fn resolve_normalized(&self, normalized: NormalizedShareUrl) -> Result<ResolvedPost> {
        let html = self.fetch_html(&normalized.request_url).await?;
        build_post(
            &html,
            normalized.canonical_url,
            normalized.post_id,
            normalized.has_access_params,
        )
    }

    async fn fetch_html(&self, url: &Url) -> Result<String> {
        let mut current = url.clone();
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
                        &crate::platforms::util::err_request_timeout(crate::PlatformId::Coolapk),
                        &crate::platforms::util::err_connect_failed(crate::PlatformId::Coolapk),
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
            let bytes = read_body_limited(response, MAX_HTML_BYTES, |error| {
                map_network_error(
                    error,
                    &crate::platforms::util::err_request_timeout(crate::PlatformId::Coolapk),
                    &crate::platforms::util::err_connect_failed(crate::PlatformId::Coolapk),
                )
            })
            .await?;
            return String::from_utf8(bytes).map_err(|_| Error::UpstreamChanged);
        }
        Err(Error::UpstreamChanged)
    }
}

impl PlatformResolver for CoolapkResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }

    /// Uses the request URL so `shareKey` / `s` survive routing through the hub.
    async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_request_url(input)?;
        CoolapkResolver::resolve_url(self, &url).await
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        CoolapkResolver::resolve_url(self, url).await
    }
}

/// Redirects may only stay on the reviewed article host over HTTPS.
fn validate_redirect(url: Url) -> Result<Url> {
    if !is_article_host(&url) {
        return Err(Error::UpstreamChanged);
    }
    Ok(strip_fragment(&url))
}

pub(super) fn map_status(status: StatusCode) -> Result<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
        // Upstream answers a deleted or missing post with HTTP 400, not 404.
        StatusCode::BAD_REQUEST => Err(Error::NotFound),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        status => Err(crate::platforms::util::err_upstream_http(status.as_u16())),
    }
}
