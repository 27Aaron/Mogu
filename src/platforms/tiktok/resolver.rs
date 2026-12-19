use std::{fmt, time::Duration};

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, ACCEPT_LANGUAGE, COOKIE, LOCATION, REFERER, USER_AGENT},
};
use url::Url;

use crate::{
    Error, PlatformId, ResolvedPost, Result,
    auth::{CookieCredential, CredentialStatus, assess_cookie_for_platform},
    media::{YtDlpConfig, ytdlp},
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
    parse::{build_post_from_universal, build_post_from_ytdlp, extract_universal_data},
    share::{extract_item_id, is_allowed_tiktok_host, is_short_link},
};

const MAX_HTML_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 8;

#[derive(Clone)]
pub struct TikTokResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    cookie: Option<CookieCredential>,
}

impl fmt::Debug for TikTokResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TikTokResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .finish_non_exhaustive()
    }
}

impl TikTokResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_cookie(cookie: impl Into<String>) -> Result<Self> {
        let cred = CookieCredential::new(cookie)
            .ok_or_else(|| crate::platforms::util::err_cookie_empty("TIKTOK_COOKIE"))?;
        Self::with_options(ResolverOptions::default().with_cookie(Some(cred)))
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(DEFAULT_RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Tiktok),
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
            PlatformId::Tiktok,
            self.cookie.as_ref().map(CookieCredential::as_str),
        )
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(url, &["tiktok.com"])?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Tiktok),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let resolved = if is_short_link(url) {
            self.expand_short_link(url).await?
        } else {
            url.clone()
        };
        let aweme_id = extract_item_id(&resolved).ok_or(Error::UnsupportedUrl)?;

        match self.resolve_from_html(&aweme_id).await {
            Ok(post) => Ok(post),
            Err(primary_error) => {
                if matches!(primary_error, Error::NotFound | Error::LoginRequired) {
                    return Err(primary_error);
                }
                let ytdlp_timeout = self
                    .timeout
                    .saturating_sub(Duration::from_secs(3))
                    .max(Duration::from_secs(5));
                let config = YtDlpConfig::new()
                    .with_metadata_timeout(ytdlp_timeout)
                    .with_proxy(self.proxy.clone())
                    .with_cookie_header(
                        self.cookie.as_ref().map(CookieCredential::as_str),
                        "tiktok.com",
                    );
                let info = ytdlp::fetch_info(&resolved, &config)
                    .await
                    .map_err(|_| primary_error)?;
                build_post_from_ytdlp(&resolved, info)
            }
        }
    }

    async fn resolve_from_html(&self, aweme_id: &str) -> Result<ResolvedPost> {
        // Photo posts also expose webapp.video-detail on the `/video/` route.
        let page_url = Url::parse(&format!("https://www.tiktok.com/@_/video/{aweme_id}"))
            .map_err(|_| Error::UpstreamChanged)?;
        let mut req = self
            .client
            .get(page_url)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .header(
                ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header(ACCEPT_LANGUAGE, "en-US,en;q=0.9")
            .header(REFERER, "https://www.tiktok.com/");
        if let Some(cookie) = &self.cookie {
            req = req.header(COOKIE, cookie.as_str());
        }
        let response = req.send().await.map_err(|error| {
            map_network_error(
                &error,
                &crate::platforms::util::err_page_request_timeout(crate::PlatformId::Tiktok),
                &crate::platforms::util::err_page_request_failed(crate::PlatformId::Tiktok),
            )
        })?;
        if response.status().is_redirection()
            && response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|loc| response.url().join(loc).ok())
                .is_some_and(|dest| dest.path().starts_with("/login"))
        {
            return Err(Error::LoginRequired);
        }
        match response.status() {
            StatusCode::NOT_FOUND | StatusCode::GONE => return Err(Error::NotFound),
            StatusCode::TOO_MANY_REQUESTS => return Err(Error::RateLimited),
            status if !status.is_success() => {
                return Err(crate::platforms::util::err_page_http(
                    crate::PlatformId::Tiktok,
                    status.as_u16(),
                ));
            }
            _ => {}
        }
        let bytes = read_body_limited(response, MAX_HTML_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_page_read_timeout(crate::PlatformId::Tiktok),
                &crate::platforms::util::err_page_read_failed(crate::PlatformId::Tiktok),
            )
        })
        .await?;
        let html = String::from_utf8(bytes).map_err(|_| Error::UpstreamChanged)?;
        let scope = extract_universal_data(&html).ok_or(Error::UpstreamChanged)?;
        build_post_from_universal(aweme_id, &scope)
    }

    async fn expand_short_link(&self, url: &Url) -> Result<Url> {
        let mut current = url.clone();
        for _ in 0..MAX_REDIRECTS {
            if !is_allowed_tiktok_host(&current) {
                return Err(crate::platforms::util::err_short_url_redirect_disallowed(
                    crate::PlatformId::Tiktok,
                ));
            }
            let response = self
                .client
                .get(current.clone())
                .header(USER_AGENT, USER_AGENT_VALUE)
                .send()
                .await
                .map_err(|error| {
                    map_network_error(
                        &error,
                        &crate::platforms::util::err_short_url_request_timeout(
                            crate::PlatformId::Tiktok,
                        ),
                        &crate::platforms::util::err_short_url_request_failed(
                            crate::PlatformId::Tiktok,
                        ),
                    )
                })?;
            if !response.status().is_redirection() {
                return Ok(response.url().clone());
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
            if !is_allowed_tiktok_host(&current) {
                return Err(crate::platforms::util::err_short_url_redirect_disallowed(
                    crate::PlatformId::Tiktok,
                ));
            }
            if extract_item_id(&current).is_some() {
                return Ok(current);
            }
        }
        Err(crate::platforms::util::err_short_url_redirect_too_many(
            crate::PlatformId::Tiktok,
        ))
    }
}

impl PlatformResolver for TikTokResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        Self::resolve_url(self, url).await
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }
}
