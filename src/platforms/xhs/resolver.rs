use std::{fmt, time::Duration};

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, COOKIE, LOCATION, REFERER, USER_AGENT},
};
use url::Url;

use crate::{
    Error, FallbackStage, PlatformId, ResolvedPost, Result,
    auth::{CookieCredential, CredentialStatus, assess_cookie_for_platform},
    fallback::run_fallback,
    platforms::{
        PlatformResolver, PlatformSpec,
        util::{
            DEFAULT_RESOLVE_TIMEOUT, ResolverOptions, map_network_error, read_body_limited,
            resolve_with_timeout, resolver_http_client_with_proxy,
        },
    },
};

use super::{
    SPEC, extract_share_url,
    hosts::USER_AGENT_VALUE,
    parse::{extract_initial_state, parse_initial_state},
    share::{extract_note_id, is_allowed_xhs_host, is_short_link},
    sign::{generate_a1, generate_web_id},
};

const PC_ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8";
const MOBILE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) \
    AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";
const MOBILE_ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
const MAX_HTML_BYTES: usize = 6 * 1024 * 1024;
const MAX_REDIRECTS: usize = 8;

#[derive(Clone)]
pub struct XhsResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    cookie: Option<CookieCredential>,
}

impl fmt::Debug for XhsResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("XhsResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .finish_non_exhaustive()
    }
}

impl XhsResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_cookie(cookie: impl Into<String>) -> Result<Self> {
        let cred = CookieCredential::new(cookie)
            .ok_or_else(|| crate::platforms::util::err_cookie_empty("XHS_COOKIE"))?;
        Self::with_options(ResolverOptions::default().with_cookie(Some(cred)))
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(DEFAULT_RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Xhs),
        )?;
        Ok(Self {
            client,
            timeout,
            proxy: options.proxy,
            cookie: options.cookie,
        })
    }

    pub fn credential_status(&self) -> CredentialStatus {
        assess_cookie_for_platform(
            PlatformId::Xhs,
            self.cookie.as_ref().map(CookieCredential::as_str),
        )
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(
            url,
            &["xiaohongshu.com", "xhslink.com", "rednote.com"],
        )?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Xhs),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let resolved = if is_short_link(url) {
            self.expand_short_link(url).await?
        } else {
            url.clone()
        };
        let note_id = extract_note_id(&resolved).ok_or(Error::UnsupportedUrl)?;

        let mut stages: Vec<FallbackStage<'_, ResolvedPost>> = Vec::new();
        if let Some(cookie) = self.cookie.clone() {
            let target = resolved.clone();
            let id = note_id.clone();
            stages.push(FallbackStage::new("cookie-pc", true, move || async move {
                self.fetch_and_parse(
                    &target,
                    &id,
                    USER_AGENT_VALUE,
                    PC_ACCEPT,
                    Some(cookie.as_str()),
                )
                .await
            }));
        }
        {
            let target = resolved.clone();
            let id = note_id.clone();
            stages.push(FallbackStage::new("mobile-h5", false, move || async move {
                self.fetch_and_parse(&target, &id, MOBILE_UA, MOBILE_ACCEPT, None)
                    .await
            }));
        }
        {
            let target = resolved.clone();
            let id = note_id.clone();
            stages.push(FallbackStage::new("guest-pc", false, move || async move {
                let a1 = generate_a1();
                let web_id = generate_web_id(&a1);
                let guest_cookie = format!("a1={a1}; webId={web_id}; xsecappid=xhs-pc-web");
                self.fetch_and_parse(
                    &target,
                    &id,
                    USER_AGENT_VALUE,
                    PC_ACCEPT,
                    Some(&guest_cookie),
                )
                .await
            }));
        }

        // Only stop early on definitive NotFound; LoginRequired/RateLimited on one route can succeed on H5/guest.
        run_fallback(stages, |err| matches!(err, Error::NotFound)).await
    }

    async fn fetch_and_parse(
        &self,
        url: &Url,
        note_id: &str,
        ua: &str,
        accept: &str,
        cookie: Option<&str>,
    ) -> Result<ResolvedPost> {
        let mut current = url.clone();
        for _ in 0..MAX_REDIRECTS {
            if !is_allowed_xhs_host(&current) {
                return Err(crate::platforms::util::err_redirect_disallowed(
                    crate::PlatformId::Xhs,
                ));
            }
            let mut req = self
                .client
                .get(current.clone())
                .header(USER_AGENT, ua)
                .header(ACCEPT, accept)
                .header(REFERER, "https://www.xiaohongshu.com/");
            if let Some(c) = cookie
                && is_xhs_cookie_host(&current)
            {
                req = req.header(COOKIE, c);
            }
            let response = req.send().await.map_err(|error| {
                map_network_error(
                    &error,
                    &crate::platforms::util::err_page_request_timeout(crate::PlatformId::Xhs),
                    &crate::platforms::util::err_page_request_failed(crate::PlatformId::Xhs),
                )
            })?;
            if response.status().is_redirection() {
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or(Error::UpstreamChanged)?;
                current = current.join(location).map_err(|_| Error::UpstreamChanged)?;
                if current.scheme() == "http" {
                    let _ = current.set_scheme("https");
                }
                check_redirect_path(current.path())?;
                continue;
            }
            check_redirect_path(response.url().path())?;
            match response.status() {
                StatusCode::NOT_FOUND | StatusCode::GONE => return Err(Error::NotFound),
                StatusCode::TOO_MANY_REQUESTS => return Err(Error::RateLimited),
                status if !status.is_success() => {
                    return Err(crate::platforms::util::err_page_http(
                        crate::PlatformId::Xhs,
                        status.as_u16(),
                    ));
                }
                _ => {}
            }
            let bytes = read_body_limited(response, MAX_HTML_BYTES, |error| {
                map_network_error(
                    error,
                    &crate::platforms::util::err_page_read_timeout(crate::PlatformId::Xhs),
                    &crate::platforms::util::err_page_read_failed(crate::PlatformId::Xhs),
                )
            })
            .await?;
            let html = String::from_utf8(bytes).map_err(|_| Error::UpstreamChanged)?;
            let state = extract_initial_state(&html)?;
            return parse_initial_state(note_id, &state);
        }
        Err(crate::platforms::util::err_redirect_too_many(
            crate::PlatformId::Xhs,
        ))
    }

    async fn expand_short_link(&self, url: &Url) -> Result<Url> {
        let mut current = url.clone();
        for _ in 0..MAX_REDIRECTS {
            if !is_allowed_xhs_host(&current) {
                return Err(crate::platforms::util::err_short_url_redirect_disallowed(
                    crate::PlatformId::Xhs,
                ));
            }
            let response = self
                .client
                .get(current.clone())
                .header(USER_AGENT, MOBILE_UA)
                .header(ACCEPT, MOBILE_ACCEPT)
                .send()
                .await
                .map_err(|error| {
                    map_network_error(
                        &error,
                        &crate::platforms::util::err_short_url_request_timeout(
                            crate::PlatformId::Xhs,
                        ),
                        &crate::platforms::util::err_short_url_request_failed(
                            crate::PlatformId::Xhs,
                        ),
                    )
                })?;
            if !response.status().is_redirection() {
                check_redirect_path(response.url().path())?;
                match response.status() {
                    StatusCode::NOT_FOUND | StatusCode::GONE => return Err(Error::NotFound),
                    StatusCode::TOO_MANY_REQUESTS => return Err(Error::RateLimited),
                    status if !status.is_success() => {
                        return Err(crate::platforms::util::err_page_http(
                            crate::PlatformId::Xhs,
                            status.as_u16(),
                        ));
                    }
                    _ => return Ok(response.url().clone()),
                }
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(Error::UpstreamChanged)?;
            current = current.join(location).map_err(|_| Error::UpstreamChanged)?;
            if current.scheme() == "http" {
                let _ = current.set_scheme("https");
            }
            if !is_allowed_xhs_host(&current) {
                return Err(crate::platforms::util::err_short_url_redirect_disallowed(
                    crate::PlatformId::Xhs,
                ));
            }
            check_redirect_path(current.path())?;
            if extract_note_id(&current).is_some() {
                return Ok(current);
            }
        }
        Err(crate::platforms::util::err_short_url_redirect_too_many(
            crate::PlatformId::Xhs,
        ))
    }
}

fn is_xhs_cookie_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str().is_some_and(|host| {
            let h = host.to_ascii_lowercase();
            h == "xiaohongshu.com" || h.ends_with(".xiaohongshu.com")
        })
}

fn check_redirect_path(path: &str) -> Result<()> {
    if path.contains("/login") || path.contains("/website-login/") {
        return Err(Error::LoginRequired);
    }
    if path.contains("/404/sec") {
        return Err(Error::RateLimited);
    }
    if path.contains("/404") {
        return Err(Error::NotFound);
    }
    Ok(())
}

impl PlatformResolver for XhsResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        Self::resolve_url(self, url).await
    }
}
