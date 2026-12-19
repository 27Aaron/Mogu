//! Network orchestration for public Weibo posts.

use std::time::Duration;

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, CONTENT_TYPE, COOKIE, LOCATION, REFERER, USER_AGENT},
};
use serde_json::Value;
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
    parse::{build_status, build_tv},
    share::{ShareTarget, extract_share_url, is_page_host, normalize_share_url},
    visitor::VisitorCache,
};

const RESOLVE_TIMEOUT: Duration = DEFAULT_RESOLVE_TIMEOUT;
const STATUS_API: &str = "https://weibo.com/ajax/statuses/show";
const TV_API: &str = "https://weibo.com/tv/api/component";
const PAGE_REFERER: &str = "https://weibo.com";
const TV_REFERER: &str = "https://weibo.com/tv/home";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

#[derive(Clone)]
pub struct WeiboResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    visitor: VisitorCache,
}

impl std::fmt::Debug for WeiboResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WeiboResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .finish_non_exhaustive()
    }
}

impl WeiboResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Weibo),
        )?;
        Ok(Self {
            client,
            timeout,
            proxy: options.proxy,
            visitor: VisitorCache::default(),
        })
    }

    /// Exposes the visitor cache to adapter tests. Test-only.
    #[cfg(test)]
    pub(super) fn visitor_cache(&self) -> &VisitorCache {
        &self.visitor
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
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Weibo),
        )
        .await
    }

    async fn resolve_normalized(&self, target: ShareTarget) -> Result<ResolvedPost> {
        match target {
            ShareTarget::Status { id, canonical_url } => {
                self.fetch_status_post(&id, canonical_url).await
            }
            ShareTarget::Tv { oid, canonical_url } => self.fetch_tv_post(&oid, canonical_url).await,
            ShareTarget::Short { url } => {
                let target = self.expand_short(url).await?;
                Box::pin(self.resolve_normalized(target)).await
            }
        }
    }

    async fn fetch_status_post(&self, id: &str, canonical_url: Url) -> Result<ResolvedPost> {
        let payload = self
            .with_visitor_cookie(VisitorRequest::Status { id })
            .await?;
        build_status(&payload, canonical_url, id.to_owned())
    }

    async fn fetch_tv_post(&self, oid: &str, canonical_url: Url) -> Result<ResolvedPost> {
        let payload = self.with_visitor_cookie(VisitorRequest::Tv { oid }).await?;
        build_tv(&payload, canonical_url, oid.to_owned())
    }

    /// Uses a fresh cached visitor cookie when available; otherwise requests
    /// anonymously first and falls back to fetching a visitor cookie on demand.
    async fn with_visitor_cookie(&self, request: VisitorRequest<'_>) -> Result<Vec<u8>> {
        if let Some(cached_cookie) = self.visitor.get_cached().await {
            if let FetchOutcome::Payload(payload) =
                self.visitor_request(request, Some(&cached_cookie)).await?
            {
                return Ok(payload);
            }
            self.visitor.invalidate(&cached_cookie).await;
        } else if let FetchOutcome::Payload(payload) = self.visitor_request(request, None).await? {
            return Ok(payload);
        }
        let (cookie, cached) = self.visitor.get_or_fetch(&self.client).await?;
        if let FetchOutcome::Payload(payload) = self.visitor_request(request, Some(&cookie)).await?
        {
            return Ok(payload);
        }
        // Upstream rejected the cookie, so it is never kept. A cached one is
        // replaced exactly once; a freshly fetched one that is still rejected
        // ends the flow instead of retrying.
        self.visitor.invalidate(&cookie).await;
        if cached {
            let (cookie, _) = self.visitor.get_or_fetch(&self.client).await?;
            if let FetchOutcome::Payload(payload) =
                self.visitor_request(request, Some(&cookie)).await?
            {
                return Ok(payload);
            }
            self.visitor.invalidate(&cookie).await;
        }
        Err(Error::UpstreamChanged)
    }

    async fn visitor_request(
        &self,
        request: VisitorRequest<'_>,
        cookie: Option<&str>,
    ) -> Result<FetchOutcome> {
        match request {
            VisitorRequest::Status { id } => self.request_status(id, cookie).await,
            VisitorRequest::Tv { oid } => self.request_tv(oid, cookie).await,
        }
    }

    async fn request_status(&self, id: &str, cookie: Option<&str>) -> Result<FetchOutcome> {
        let url = Url::parse_with_params(STATUS_API, [("id", id), ("isGetLongText", "true")])
            .map_err(|_| Error::UpstreamChanged)?;
        let mut request = self
            .client
            .get(url)
            .header(ACCEPT, "application/json, text/plain, */*")
            .header(REFERER, PAGE_REFERER)
            .header(USER_AGENT, USER_AGENT_VALUE);
        if let Some(cookie) = cookie {
            request = request.header(COOKIE, cookie);
        }
        let response = request.send().await.map_err(|error| {
            map_network_error(
                &error,
                &crate::platforms::util::err_request_timeout(crate::PlatformId::Weibo),
                &crate::platforms::util::err_connect_failed(crate::PlatformId::Weibo),
            )
        })?;
        if response.status().is_redirection() {
            if redirects_to_visitor(&response) {
                return Ok(FetchOutcome::NeedsVisitor);
            }
            return Err(Error::UpstreamChanged);
        }
        map_status(response.status())?;
        let bytes = read_body_limited(response, MAX_RESPONSE_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_request_timeout(crate::PlatformId::Weibo),
                &crate::platforms::util::err_connect_failed(crate::PlatformId::Weibo),
            )
        })
        .await?;
        classify_status(bytes)
    }

    async fn request_tv(&self, oid: &str, cookie: Option<&str>) -> Result<FetchOutcome> {
        let mut url = Url::parse(TV_API).map_err(|_| Error::UpstreamChanged)?;
        url.query_pairs_mut()
            .append_pair("page", &format!("/tv/show/{oid}"));
        let payload = serde_json::json!({ "Component_Play_Playinfo": { "oid": oid } }).to_string();
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("data", &payload)
            .finish();
        let mut request = self
            .client
            .post(url)
            .header(ACCEPT, "application/json, text/plain, */*")
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(REFERER, TV_REFERER)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .body(body);
        if let Some(cookie) = cookie {
            request = request.header(COOKIE, cookie);
        }
        let response = request.send().await.map_err(|error| {
            map_network_error(
                &error,
                &crate::platforms::util::err_request_timeout(crate::PlatformId::Weibo),
                &crate::platforms::util::err_connect_failed(crate::PlatformId::Weibo),
            )
        })?;
        if response.status().is_redirection() {
            if redirects_to_visitor(&response) {
                return Ok(FetchOutcome::NeedsVisitor);
            }
            return Err(Error::UpstreamChanged);
        }
        map_status(response.status())?;
        let bytes = read_body_limited(response, MAX_RESPONSE_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_request_timeout(crate::PlatformId::Weibo),
                &crate::platforms::util::err_connect_failed(crate::PlatformId::Weibo),
            )
        })
        .await?;
        if is_json(&bytes) {
            Ok(FetchOutcome::Payload(bytes))
        } else if looks_like_html(&bytes) {
            Ok(FetchOutcome::NeedsVisitor)
        } else {
            Err(Error::UpstreamChanged)
        }
    }

    async fn expand_short(&self, start: Url) -> Result<ShareTarget> {
        let mut current = start;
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
                        &crate::platforms::util::err_request_timeout(crate::PlatformId::Weibo),
                        &crate::platforms::util::err_connect_failed(crate::PlatformId::Weibo),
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
                if let Ok(target) = short_link_target(&current) {
                    return Ok(target);
                }
                continue;
            }

            map_status(response.status())?;
            return short_link_target(&current);
        }
        Err(Error::UpstreamChanged)
    }
}

/// Maps the page a short link finally lands on. A reviewed page host without
/// a content path means the link expired or points at content this adapter
/// does not support; neither is an upstream API change.
pub(super) fn short_link_target(url: &Url) -> Result<ShareTarget> {
    match normalize_share_url(url) {
        Ok(target @ ShareTarget::Status { .. }) | Ok(target @ ShareTarget::Tv { .. }) => Ok(target),
        _ => Err(Error::UnsupportedUrl),
    }
}

impl PlatformResolver for WeiboResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        WeiboResolver::resolve_url(self, url).await
    }
}

/// Redirects may only stay on the reviewed Weibo page hosts.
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

fn is_json(payload: &[u8]) -> bool {
    payload
        .iter()
        .find(|byte| !byte.is_ascii_whitespace())
        .is_some_and(|byte| *byte == b'{')
}

fn looks_like_html(payload: &[u8]) -> bool {
    payload
        .iter()
        .find(|byte| !byte.is_ascii_whitespace())
        .is_some_and(|byte| *byte == b'<')
}

enum FetchOutcome {
    Payload(Vec<u8>),
    NeedsVisitor,
}

/// The visitor-gated request a resolve needs.
#[derive(Clone, Copy)]
enum VisitorRequest<'a> {
    Status { id: &'a str },
    Tv { oid: &'a str },
}

fn classify_status(bytes: Vec<u8>) -> Result<FetchOutcome> {
    if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
        if value.get("ok").and_then(Value::as_i64) == Some(-100) {
            return Ok(FetchOutcome::NeedsVisitor);
        }
        return Ok(FetchOutcome::Payload(bytes));
    }
    if looks_like_html(&bytes) {
        Ok(FetchOutcome::NeedsVisitor)
    } else {
        Err(Error::UpstreamChanged)
    }
}

fn redirects_to_visitor(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|location| location.contains("passport.weibo.com/visitor"))
}

pub(super) fn map_status(status: StatusCode) -> Result<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        status if status.as_u16() == 418 => Err(Error::RateLimited),
        status if status.is_redirection() => Err(Error::UpstreamChanged),
        status => Err(crate::platforms::util::err_upstream_http(status.as_u16())),
    }
}
