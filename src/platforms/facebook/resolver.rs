use std::{fmt, time::Duration};

use url::Url;

use crate::{
    ResolvedPost, Result,
    media::{YtDlpConfig, ytdlp},
    platforms::{
        PlatformResolver, PlatformSpec,
        util::{ResolverOptions, resolve_with_timeout},
    },
};

use super::{SPEC, extract_share_url, parse::build_post_from_ytdlp};

const DEFAULT_YTDLP_RESOLVE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct FacebookResolver {
    timeout: Duration,
    proxy: Option<Url>,
}

impl fmt::Debug for FacebookResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FacebookResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .finish()
    }
}

impl FacebookResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        Ok(Self {
            timeout: options.timeout.unwrap_or(DEFAULT_YTDLP_RESOLVE_TIMEOUT),
            proxy: options.proxy,
        })
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(url, &["facebook.com", "fb.watch"])?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout.saturating_add(Duration::from_secs(5)),
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Facebook),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let config = YtDlpConfig::new()
            .with_metadata_timeout(self.timeout)
            .with_proxy(self.proxy.clone());
        let info = ytdlp::fetch_info(url, &config).await?;
        build_post_from_ytdlp(url, info)
    }
}

impl PlatformResolver for FacebookResolver {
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
