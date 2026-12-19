//! Network orchestration for Douyin videos.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, ACCEPT_LANGUAGE, COOKIE, LOCATION, USER_AGENT},
};
use url::Url;

use crate::{
    Error, ResolvedPost, Result,
    auth::{CookieCredential, CredentialStatus, assess_cookie_for_platform},
    platforms::{
        PlatformResolver, PlatformSpec,
        util::{
            ResolverOptions, map_network_error, read_body_limited, resolve_with_timeout,
            resolver_http_client_with_proxy,
        },
    },
};

use super::{
    SPEC, extract_share_url,
    mobile::{self, MobileDevice},
    parse::{
        build_post_from_aweme_detail, build_post_from_router, parse_any_page_data,
        parse_router_data,
    },
    share::{extract_aweme_id, is_allowed_redirect_host, is_short_link_host},
};

const RESOLVE_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_SHORTLINK_REDIRECTS: usize = 8;
const MAX_HTML_BYTES: usize = 2 * 1024 * 1024;
const MOBILE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 16_6 like Mac OS X) \
    AppleWebKit/605.1.15 (KHTML, like Gecko) Version/16.6 Mobile/15E148 Safari/604.1";

fn map_douyin_network_error(error: &reqwest::Error) -> Error {
    map_network_error(
        error,
        &crate::platforms::util::err_request_timeout(crate::PlatformId::Douyin),
        &crate::platforms::util::err_request_failed(crate::PlatformId::Douyin),
    )
}

/// Returns whether the share-page HTML fallback may run after the mobile path
/// failed with `error`.
///
/// Throttling is definitive: another request path would only deepen it. Every
/// other failure leaves the fallback a chance, because it reads different
/// endpoints than the signed mobile API.
fn should_try_html_fallback(error: &Error) -> bool {
    !matches!(error, Error::RateLimited)
}

#[derive(Clone)]
pub struct DouyinResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    cookie: Option<CookieCredential>,
    device: Arc<Mutex<Option<MobileDevice>>>,
}

impl std::fmt::Debug for DouyinResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DouyinResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .finish_non_exhaustive()
    }
}

impl DouyinResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_cookie(cookie: impl Into<String>) -> Result<Self> {
        let cred = CookieCredential::new(cookie)
            .ok_or_else(|| crate::platforms::util::err_cookie_empty("DOUYIN_COOKIE"))?;
        Self::with_options(ResolverOptions::default().with_cookie(Some(cred)))
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Douyin),
        )?;
        Ok(Self {
            client,
            timeout,
            proxy: options.proxy,
            cookie: options.cookie,
            device: Arc::new(Mutex::new(MobileDevice::from_env())),
        })
    }

    pub fn credential_status(&self) -> CredentialStatus {
        assess_cookie_for_platform(
            crate::PlatformId::Douyin,
            self.cookie.as_ref().map(CookieCredential::as_str),
        )
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(url, &["douyin.com", "iesdouyin.com"])?;
        let url = extract_share_url(url.as_str())?;
        self.resolve_share_url(&url).await
    }

    async fn resolve_share_url(&self, url: &Url) -> Result<ResolvedPost> {
        resolve_with_timeout(
            self.timeout,
            self.resolve_url_inner(url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Douyin),
        )
        .await
    }

    async fn resolve_url_inner(&self, url: &Url) -> Result<ResolvedPost> {
        let expanded = self.expand_short_link(url).await?;
        let aweme_id = extract_aweme_id(expanded.as_str()).ok_or(Error::UnsupportedUrl)?;
        let mut device = self
            .device
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mobile_error =
            match mobile::fetch_aweme_detail(&self.client, &mut device, &aweme_id).await {
                Ok(payload) => {
                    *self
                        .device
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = device;
                    return build_post_from_aweme_detail(&aweme_id, &payload);
                }
                Err(error) => {
                    *self
                        .device
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = device;
                    error
                }
            };

        // A throttling answer is definitive: a second request path to the same
        // upstream would only deepen it.
        if !should_try_html_fallback(&mobile_error) {
            tracing::debug!(
                event = "douyin_mobile_detail_throttled",
                error = %mobile_error,
                "signed mobile detail was throttled; skipping the share-page HTML fallback"
            );
            return Err(mobile_error);
        }
        tracing::debug!(
            event = "douyin_mobile_detail_failed",
            error = %mobile_error,
            "signed mobile detail failed; trying share-page HTML fallback"
        );
        match self.resolve_from_html(&aweme_id).await {
            Ok(post) => Ok(post),
            Err(fallback_error) => {
                // The mobile error is the more specific one to surface; the
                // fallback's is logged for diagnosis only.
                tracing::debug!(
                    event = "douyin_html_fallback_failed",
                    error = %fallback_error,
                    "share-page HTML fallback failed"
                );
                Err(mobile_error)
            }
        }
    }

    async fn resolve_from_html(&self, aweme_id: &str) -> Result<ResolvedPost> {
        let html = self.fetch_share_html(aweme_id).await?;
        match parse_router_data(&html).and_then(|router| build_post_from_router(aweme_id, &router))
        {
            Ok(post) => Ok(post),
            Err(primary_error) => {
                let fallback_html = match self.fetch_www_video_html(aweme_id).await {
                    Ok(html) => html,
                    Err(error) => {
                        tracing::debug!(
                            event = "douyin_www_video_page_failed",
                            error = %error,
                            "www video page fetch failed"
                        );
                        return Err(primary_error);
                    }
                };
                let router = parse_any_page_data(&fallback_html).map_err(|_| primary_error)?;
                build_post_from_router(aweme_id, &router)
            }
        }
    }

    async fn expand_short_link(&self, url: &Url) -> Result<Url> {
        if !is_short_link_host(url) {
            return Ok(url.clone());
        }

        let mut current = url.clone();
        for _ in 0..MAX_SHORTLINK_REDIRECTS {
            if !is_allowed_redirect_host(&current) {
                return Err(crate::platforms::util::err_short_url_redirect_disallowed(
                    crate::PlatformId::Douyin,
                ));
            }

            let response = self
                .client
                .get(current.clone())
                .header(USER_AGENT, MOBILE_UA)
                .header(ACCEPT, "text/html,application/xhtml+xml")
                .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
                .send()
                .await
                .map_err(|error| map_douyin_network_error(&error))?;

            let status = response.status();
            if !status.is_redirection() {
                return match status {
                    StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
                    StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
                    status if !status.is_success() => {
                        let code = status.as_u16().to_string();
                        Err(Error::Network(crate::i18n::tf(
                            "platform.douyin.short_url_http",
                            &[("status", &code)],
                        )))
                    }
                    _ => extract_aweme_id(response.url().as_str())
                        .map(|_| response.url().clone())
                        .ok_or(Error::UpstreamChanged),
                };
            }

            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| {
                    Error::Network(
                        crate::i18n::t("platform.douyin.short_url_missing_location").into(),
                    )
                })?;
            current = current.join(location).map_err(|_| {
                Error::Network(crate::i18n::t("platform.douyin.short_url_invalid_location").into())
            })?;

            if !is_allowed_redirect_host(&current) {
                return Err(crate::platforms::util::err_short_url_redirect_disallowed(
                    crate::PlatformId::Douyin,
                ));
            }

            if extract_aweme_id(current.as_str()).is_some() {
                return Ok(current);
            }
        }

        Err(crate::platforms::util::err_short_url_redirect_too_many(
            crate::PlatformId::Douyin,
        ))
    }

    async fn fetch_share_html(&self, aweme_id: &str) -> Result<String> {
        let share_url = Url::parse(&format!("https://www.iesdouyin.com/share/video/{aweme_id}"))
            .map_err(|_| Error::UpstreamChanged)?;
        self.fetch_html(share_url).await
    }

    async fn fetch_www_video_html(&self, aweme_id: &str) -> Result<String> {
        let page = Url::parse(&format!("https://www.douyin.com/video/{aweme_id}"))
            .map_err(|_| Error::UpstreamChanged)?;
        self.fetch_html(page).await
    }

    async fn fetch_html(&self, url: Url) -> Result<String> {
        let mut request = self
            .client
            .get(url.clone())
            .header(USER_AGENT, MOBILE_UA)
            .header(ACCEPT, "text/html,application/xhtml+xml")
            .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8");
        if let Some(cookie) = self.cookie.as_ref()
            && url
                .host_str()
                .is_some_and(|host| host == "douyin.com" || host.ends_with(".douyin.com"))
        {
            request = request.header(COOKIE, cookie.as_str());
        }
        let response = request
            .send()
            .await
            .map_err(|error| map_douyin_network_error(&error))?;

        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(Error::RateLimited);
        }
        if status == StatusCode::NOT_FOUND {
            return Err(Error::NotFound);
        }
        if !status.is_success() {
            return Err(crate::platforms::util::err_page_http(
                crate::PlatformId::Douyin,
                status.as_u16(),
            ));
        }

        let bytes = read_body_limited(response, MAX_HTML_BYTES, map_douyin_network_error).await?;
        String::from_utf8(bytes).map_err(|_| Error::UpstreamChanged)
    }
}

impl PlatformResolver for DouyinResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        DouyinResolver::resolve_url(self, url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_fallback_is_skipped_only_when_throttled() {
        assert!(!should_try_html_fallback(&Error::RateLimited));
        for error in [
            Error::NotFound,
            Error::UpstreamChanged,
            Error::MediaUnavailable,
            Error::LoginRequired,
            Error::Network("抖音介面 HTTP 500".into()),
            Error::Config(String::new()),
        ] {
            assert!(should_try_html_fallback(&error), "{error:?}");
        }
    }
}
