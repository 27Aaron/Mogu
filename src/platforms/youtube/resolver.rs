use std::{fmt, time::Duration};

use url::Url;

use crate::{
    PlatformId, ResolvedPost, Result,
    auth::{CookieCredential, CredentialStatus, assess_cookie_for_platform},
    media::{YtDlpConfig, ytdlp},
    platforms::{
        PlatformResolver, PlatformSpec,
        util::{ResolverOptions, resolve_with_timeout},
    },
};

use super::{SPEC, extract_share_url, parse::build_post_from_ytdlp};

const DEFAULT_YTDLP_RESOLVE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct YouTubeResolver {
    timeout: Duration,
    proxy: Option<Url>,
    cookie: Option<CookieCredential>,
}

impl fmt::Debug for YouTubeResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("YouTubeResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .finish()
    }
}

impl YouTubeResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_cookie(cookie: impl Into<String>) -> Result<Self> {
        let cred = CookieCredential::new(cookie)
            .ok_or_else(|| crate::platforms::util::err_cookie_empty("YOUTUBE_COOKIE"))?;
        Self::with_options(ResolverOptions::default().with_cookie(Some(cred)))
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        Ok(Self {
            timeout: options.timeout.unwrap_or(DEFAULT_YTDLP_RESOLVE_TIMEOUT),
            proxy: options.proxy,
            cookie: options.cookie,
        })
    }

    pub fn credential_status(&self) -> CredentialStatus {
        assess_cookie_for_platform(
            PlatformId::Youtube,
            self.cookie.as_ref().map(CookieCredential::as_str),
        )
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(url, &["youtube.com", "youtu.be"])?;
        let url = extract_share_url(url.as_str())?;
        // Leave a small grace window beyond `metadata_timeout` so `ytdlp::fetch_info`
        // can cleanly SIGTERM/SIGKILL its process group before cancellation.
        resolve_with_timeout(
            self.timeout.saturating_add(Duration::from_secs(5)),
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Youtube),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let config = YtDlpConfig::new()
            .with_metadata_timeout(self.timeout)
            .with_proxy(self.proxy.clone())
            .with_cookie_header(
                self.cookie.as_ref().map(CookieCredential::as_str),
                "youtube.com",
            );
        let info = ytdlp::fetch_info(url, &config).await?;
        build_post_from_ytdlp(url, info)
    }
}

impl PlatformResolver for YouTubeResolver {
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
