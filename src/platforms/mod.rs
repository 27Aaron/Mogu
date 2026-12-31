//! Platform registration, resolver contracts, and implementations.

use std::future::Future;

use url::Url;

use crate::{
    Error, PlatformId, ResolvedPost, Result,
    media::{DecryptFn, DownloadRequestIdentity},
};

pub mod bilibili;
pub mod douyin;
pub mod twitter;
pub(crate) mod util;
pub mod weibo;
pub mod weixin_channels;

pub use bilibili::BilibiliResolver;
pub use douyin::DouyinResolver;
pub use twitter::TwitterResolver;
pub use util::{ResolverOptions, validate_proxy_url};
pub use weibo::WeiboResolver;
pub use weixin_channels::WeixinChannelsResolver;

/// Static routing and download policy for one platform.
#[derive(Clone, Copy)]
pub struct PlatformSpec {
    id: PlatformId,
    capability_note: &'static str,
    extract_share_url: fn(&str) -> Result<Url>,
    reviewed_media_hosts: &'static [&'static str],
    download_identity: fn() -> DownloadRequestIdentity,
    decrypt: Option<DecryptFn>,
}

impl PlatformSpec {
    pub const fn new(
        id: PlatformId,
        capability_note: &'static str,
        extract_share_url: fn(&str) -> Result<Url>,
        reviewed_media_hosts: &'static [&'static str],
        download_identity: fn() -> DownloadRequestIdentity,
        decrypt: Option<DecryptFn>,
    ) -> Self {
        Self {
            id,
            capability_note,
            extract_share_url,
            reviewed_media_hosts,
            download_identity,
            decrypt,
        }
    }

    pub const fn id(self) -> PlatformId {
        self.id
    }

    pub fn capability_note(self) -> &'static str {
        crate::i18n::try_t(self.capability_note).unwrap_or(self.capability_note)
    }

    pub fn extract_share_url(self, input: &str) -> Result<Url> {
        (self.extract_share_url)(input)
    }

    pub const fn reviewed_media_hosts(self) -> &'static [&'static str] {
        self.reviewed_media_hosts
    }

    pub fn download_identity(self) -> DownloadRequestIdentity {
        (self.download_identity)()
    }

    /// Returns the platform's post-download decryption hook, if any.
    pub const fn decrypt(self) -> Option<DecryptFn> {
        self.decrypt
    }
}

impl std::fmt::Debug for PlatformSpec {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PlatformSpec")
            .field("id", &self.id)
            .field("capability_note", &self.capability_note)
            .field("reviewed_media_hosts", &self.reviewed_media_hosts)
            .finish_non_exhaustive()
    }
}

/// Registration order used for share-text matching.
pub const PLATFORM_SPECS: &[&PlatformSpec] = &[
    &bilibili::SPEC,
    &douyin::SPEC,
    &twitter::SPEC,
    &weibo::SPEC,
    &weixin_channels::SPEC,
];

/// Returns the registered spec for a stable platform id.
pub fn platform_spec(id: PlatformId) -> &'static PlatformSpec {
    match id {
        PlatformId::Bilibili => &bilibili::SPEC,
        PlatformId::Douyin => &douyin::SPEC,
        PlatformId::Twitter => &twitter::SPEC,
        PlatformId::Weibo => &weibo::SPEC,
        PlatformId::WeixinChannels => &weixin_channels::SPEC,
    }
}

/// Common interface for platform-specific URL resolution.
pub trait PlatformResolver: Sync {
    fn spec(&self) -> &'static PlatformSpec;

    fn platform_id(&self) -> PlatformId {
        self.spec().id()
    }

    /// Returns [`Error::UnsupportedUrl`] when the input belongs to another platform.
    fn extract_share_url(&self, input: &str) -> Result<Url> {
        self.spec().extract_share_url(input)
    }

    fn resolve_text(&self, input: &str) -> impl Future<Output = Result<ResolvedPost>> + Send {
        async move {
            let url = self.extract_share_url(input)?;
            self.resolve_url(&url).await
        }
    }

    fn resolve_url(&self, url: &Url) -> impl Future<Output = Result<ResolvedPost>> + Send;

    /// Returns the explicit proxy configured on this resolver, if any.
    fn proxy(&self) -> Option<&Url> {
        None
    }
}

#[derive(Debug, Clone)]
pub enum Platform {
    Bilibili(BilibiliResolver),
    Douyin(DouyinResolver),
    Twitter(TwitterResolver),
    Weibo(WeiboResolver),
    WeixinChannels(WeixinChannelsResolver),
}

impl Platform {
    /// Constructs the resolver for `id` with `options`.
    pub fn from_id(id: PlatformId, options: ResolverOptions) -> Result<Self> {
        Ok(match id {
            PlatformId::Bilibili => Self::Bilibili(BilibiliResolver::with_options(options)?),
            PlatformId::Douyin => Self::Douyin(DouyinResolver::with_options(options)?),
            PlatformId::Twitter => Self::Twitter(TwitterResolver::with_options(options)?),
            PlatformId::Weibo => Self::Weibo(WeiboResolver::with_options(options)?),
            PlatformId::WeixinChannels => {
                Self::WeixinChannels(WeixinChannelsResolver::with_options(options)?)
            }
        })
    }

    pub fn spec(&self) -> &'static PlatformSpec {
        match self {
            Self::Bilibili(resolver) => resolver.spec(),
            Self::Douyin(resolver) => resolver.spec(),
            Self::Twitter(resolver) => resolver.spec(),
            Self::Weibo(resolver) => resolver.spec(),
            Self::WeixinChannels(resolver) => resolver.spec(),
        }
    }

    pub fn platform_id(&self) -> PlatformId {
        self.spec().id()
    }

    /// Returns the human-readable platform name.
    pub fn display_name(&self) -> &'static str {
        self.platform_id().display_name()
    }

    /// Returns the platform's credential or capability requirement.
    pub fn capability_note(&self) -> &'static str {
        self.spec().capability_note()
    }

    pub fn extract_share_url(&self, input: &str) -> Result<Url> {
        self.spec().extract_share_url(input)
    }

    /// Returns whether `url`'s own host belongs to this platform, preventing
    /// `resolve_url(&Url)` from routing via an embedded URL in a query string.
    pub(crate) fn accepts_direct_url_host(&self, url: &Url) -> bool {
        let suffixes: &[&str] = match self.platform_id() {
            PlatformId::Bilibili => &["bilibili.com", "bilibili.tv", "b23.tv", "bili2233.cn"],
            PlatformId::Douyin => &["douyin.com", "iesdouyin.com"],
            PlatformId::Twitter => &[
                "x.com",
                "twitter.com",
                "fixupx.com",
                "vxtwitter.com",
                "fxtwitter.com",
            ],
            PlatformId::Weibo => &["weibo.com", "weibo.cn"],
            PlatformId::WeixinChannels => &["weixin.qq.com"],
        };
        util::ensure_direct_url_host(url, suffixes).is_ok()
    }

    pub fn proxy(&self) -> Option<&Url> {
        match self {
            Self::Bilibili(resolver) => resolver.proxy(),
            Self::Douyin(resolver) => resolver.proxy(),
            Self::Twitter(resolver) => resolver.proxy(),
            Self::Weibo(resolver) => resolver.proxy(),
            Self::WeixinChannels(resolver) => resolver.proxy(),
        }
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        match self {
            Self::Bilibili(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Douyin(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Twitter(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Weibo(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::WeixinChannels(resolver) => PlatformResolver::resolve_text(resolver, input).await,
        }
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        match self {
            Self::Bilibili(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Douyin(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Twitter(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Weibo(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::WeixinChannels(resolver) => PlatformResolver::resolve_url(resolver, url).await,
        }
    }

    pub fn as_bilibili(&self) -> Option<&BilibiliResolver> {
        match self {
            Self::Bilibili(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_douyin(&self) -> Option<&DouyinResolver> {
        match self {
            Self::Douyin(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_twitter(&self) -> Option<&TwitterResolver> {
        match self {
            Self::Twitter(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_weibo(&self) -> Option<&WeiboResolver> {
        match self {
            Self::Weibo(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_weixin_channels(&self) -> Option<&WeixinChannelsResolver> {
        match self {
            Self::WeixinChannels(resolver) => Some(resolver),
            _ => None,
        }
    }
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    for spec in PLATFORM_SPECS {
        match spec.extract_share_url(input) {
            Ok(url) => return Ok(url),
            Err(Error::UnsupportedUrl) => {}
            Err(error) => return Err(error),
        }
    }
    Err(Error::UnsupportedUrl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_share_url_accepts_bilibili() {
        let url = extract_share_url("https://www.bilibili.com/video/BV1GJ411x7h7")
            .expect("bilibili url should match");
        assert!(url.as_str().contains("BV1GJ411x7h7"));
    }

    #[test]
    fn extract_share_url_accepts_douyin() {
        let url = extract_share_url("分享 https://v.douyin.com/q75E3VmAe6A/ 给你")
            .expect("douyin share url should match");
        assert_eq!(url.as_str(), "https://v.douyin.com/q75E3VmAe6A/");
    }

    #[test]
    fn extract_share_url_accepts_weibo() {
        let url = extract_share_url("https://m.weibo.cn/status/4588187286771006")
            .expect("weibo url should match");
        assert_eq!(url.as_str(), "https://weibo.com/detail/4588187286771006");
    }

    #[test]
    fn extract_share_url_accepts_weixin_channels() {
        let url = extract_share_url("看看这个 https://weixin.qq.com/sph/AzJ7CGPYWD 不错")
            .expect("weixin channels share url should match");
        assert_eq!(url.as_str(), "https://weixin.qq.com/sph/AzJ7CGPYWD");
    }

    #[test]
    fn extract_share_url_rejects_unknown() {
        let err = extract_share_url("https://www.example.com/video/1")
            .expect_err("unknown host should be unsupported");
        assert!(matches!(err, Error::UnsupportedUrl));
    }

    #[test]
    fn registry_covers_every_platform_in_match_order() {
        assert_eq!(
            PLATFORM_SPECS
                .iter()
                .map(|spec| spec.id())
                .collect::<Vec<_>>(),
            PlatformId::ALL
        );
    }
}
