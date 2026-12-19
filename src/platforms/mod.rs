//! Platform registration, resolver contracts, and implementations.

use std::future::Future;

use url::Url;

use crate::{
    Error, PlatformId, ResolvedPost, Result,
    media::{DecryptFn, DownloadRequestIdentity},
};

pub mod bangumi;
pub mod bilibili;
pub mod coolapk;
pub mod douban;
pub mod douyin;
pub mod facebook;
pub mod instagram;
pub mod jandan;
pub mod kuaishou;
pub mod medium;
pub mod pipix;
pub mod snapchat;
pub mod threads;
pub mod tieba;
pub mod tiktok;
pub(crate) mod tls_client;
pub mod toutiao;
pub mod twitter;
pub(crate) mod util;
pub mod weibo;
pub mod weixin_article;
pub mod weixin_channels;
pub mod xhs;
pub mod xiaoheihe;
pub mod youtube;
pub mod zhihu;
pub mod zuiyou;

pub use bangumi::BangumiResolver;
pub use bilibili::BilibiliResolver;
pub use coolapk::CoolapkResolver;
pub use douban::DoubanResolver;
pub use douyin::DouyinResolver;
pub use facebook::FacebookResolver;
pub use instagram::InstagramResolver;
pub use jandan::JandanResolver;
pub use kuaishou::KuaishouResolver;
pub use medium::MediumResolver;
pub use pipix::PipixResolver;
pub use snapchat::SnapchatResolver;
pub use threads::ThreadsResolver;
pub use tieba::TiebaResolver;
pub use tiktok::TikTokResolver;
pub use toutiao::ToutiaoResolver;
pub use twitter::TwitterResolver;
pub use util::{ResolverOptions, validate_proxy_url};
pub use weibo::WeiboResolver;
pub use weixin_article::WeixinArticleResolver;
pub use weixin_channels::WeixinChannelsResolver;
pub use xhs::XhsResolver;
pub use xiaoheihe::XiaoheiheResolver;
pub use youtube::YouTubeResolver;
pub use zhihu::ZhihuResolver;
pub use zuiyou::ZuiyouResolver;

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
    &bangumi::SPEC,
    &bilibili::SPEC,
    &coolapk::SPEC,
    &douban::SPEC,
    &douyin::SPEC,
    &facebook::SPEC,
    &instagram::SPEC,
    &jandan::SPEC,
    &kuaishou::SPEC,
    &medium::SPEC,
    &pipix::SPEC,
    &snapchat::SPEC,
    &threads::SPEC,
    &tieba::SPEC,
    &tiktok::SPEC,
    &toutiao::SPEC,
    &twitter::SPEC,
    &weibo::SPEC,
    &weixin_article::SPEC,
    &weixin_channels::SPEC,
    &xhs::SPEC,
    &xiaoheihe::SPEC,
    &youtube::SPEC,
    &zhihu::SPEC,
    &zuiyou::SPEC,
];

/// Returns the registered spec for a stable platform id.
pub fn platform_spec(id: PlatformId) -> &'static PlatformSpec {
    match id {
        PlatformId::Bangumi => &bangumi::SPEC,
        PlatformId::Bilibili => &bilibili::SPEC,
        PlatformId::Coolapk => &coolapk::SPEC,
        PlatformId::Douban => &douban::SPEC,
        PlatformId::Douyin => &douyin::SPEC,
        PlatformId::Facebook => &facebook::SPEC,
        PlatformId::Instagram => &instagram::SPEC,
        PlatformId::Jandan => &jandan::SPEC,
        PlatformId::Kuaishou => &kuaishou::SPEC,
        PlatformId::Medium => &medium::SPEC,
        PlatformId::Pipix => &pipix::SPEC,
        PlatformId::Snapchat => &snapchat::SPEC,
        PlatformId::Threads => &threads::SPEC,
        PlatformId::Tieba => &tieba::SPEC,
        PlatformId::Tiktok => &tiktok::SPEC,
        PlatformId::Toutiao => &toutiao::SPEC,
        PlatformId::Twitter => &twitter::SPEC,
        PlatformId::Weibo => &weibo::SPEC,
        PlatformId::WeixinArticle => &weixin_article::SPEC,
        PlatformId::WeixinChannels => &weixin_channels::SPEC,
        PlatformId::Xhs => &xhs::SPEC,
        PlatformId::Xiaoheihe => &xiaoheihe::SPEC,
        PlatformId::Youtube => &youtube::SPEC,
        PlatformId::Zhihu => &zhihu::SPEC,
        PlatformId::Zuiyou => &zuiyou::SPEC,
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
    Bangumi(BangumiResolver),
    Bilibili(BilibiliResolver),
    Coolapk(CoolapkResolver),
    Douban(DoubanResolver),
    Douyin(DouyinResolver),
    Facebook(FacebookResolver),
    Instagram(InstagramResolver),
    Jandan(JandanResolver),
    Kuaishou(KuaishouResolver),
    Medium(MediumResolver),
    Pipix(PipixResolver),
    Snapchat(SnapchatResolver),
    Threads(ThreadsResolver),
    Tieba(TiebaResolver),
    Tiktok(TikTokResolver),
    Toutiao(ToutiaoResolver),
    Twitter(TwitterResolver),
    Weibo(WeiboResolver),
    WeixinArticle(WeixinArticleResolver),
    WeixinChannels(WeixinChannelsResolver),
    Xhs(XhsResolver),
    Xiaoheihe(XiaoheiheResolver),
    Youtube(YouTubeResolver),
    Zhihu(ZhihuResolver),
    Zuiyou(ZuiyouResolver),
}

impl Platform {
    /// Constructs the resolver for `id` with `options`.
    pub fn from_id(id: PlatformId, options: ResolverOptions) -> Result<Self> {
        Ok(match id {
            PlatformId::Bangumi => Self::Bangumi(BangumiResolver::with_options(options)?),
            PlatformId::Bilibili => Self::Bilibili(BilibiliResolver::with_options(options)?),
            PlatformId::Coolapk => Self::Coolapk(CoolapkResolver::with_options(options)?),
            PlatformId::Douban => Self::Douban(DoubanResolver::with_options(options)?),
            PlatformId::Douyin => Self::Douyin(DouyinResolver::with_options(options)?),
            PlatformId::Facebook => Self::Facebook(FacebookResolver::with_options(options)?),
            PlatformId::Instagram => Self::Instagram(InstagramResolver::with_options(options)?),
            PlatformId::Jandan => Self::Jandan(JandanResolver::with_options(options)?),
            PlatformId::Kuaishou => Self::Kuaishou(KuaishouResolver::with_options(options)?),
            PlatformId::Medium => Self::Medium(MediumResolver::with_options(options)?),
            PlatformId::Pipix => Self::Pipix(PipixResolver::with_options(options)?),
            PlatformId::Snapchat => Self::Snapchat(SnapchatResolver::with_options(options)?),
            PlatformId::Threads => Self::Threads(ThreadsResolver::with_options(options)?),
            PlatformId::Tieba => Self::Tieba(TiebaResolver::with_options(options)?),
            PlatformId::Tiktok => Self::Tiktok(TikTokResolver::with_options(options)?),
            PlatformId::Toutiao => Self::Toutiao(ToutiaoResolver::with_options(options)?),
            PlatformId::Twitter => Self::Twitter(TwitterResolver::with_options(options)?),
            PlatformId::Weibo => Self::Weibo(WeiboResolver::with_options(options)?),
            PlatformId::WeixinArticle => {
                Self::WeixinArticle(WeixinArticleResolver::with_options(options)?)
            }
            PlatformId::WeixinChannels => {
                Self::WeixinChannels(WeixinChannelsResolver::with_options(options)?)
            }
            PlatformId::Xhs => Self::Xhs(XhsResolver::with_options(options)?),
            PlatformId::Xiaoheihe => Self::Xiaoheihe(XiaoheiheResolver::with_options(options)?),
            PlatformId::Youtube => Self::Youtube(YouTubeResolver::with_options(options)?),
            PlatformId::Zhihu => Self::Zhihu(ZhihuResolver::with_options(options)?),
            PlatformId::Zuiyou => Self::Zuiyou(ZuiyouResolver::with_options(options)?),
        })
    }

    pub fn spec(&self) -> &'static PlatformSpec {
        match self {
            Self::Bangumi(resolver) => resolver.spec(),
            Self::Bilibili(resolver) => resolver.spec(),
            Self::Coolapk(resolver) => resolver.spec(),
            Self::Douban(resolver) => resolver.spec(),
            Self::Douyin(resolver) => resolver.spec(),
            Self::Facebook(resolver) => resolver.spec(),
            Self::Instagram(resolver) => resolver.spec(),
            Self::Jandan(resolver) => resolver.spec(),
            Self::Kuaishou(resolver) => resolver.spec(),
            Self::Medium(resolver) => resolver.spec(),
            Self::Pipix(resolver) => resolver.spec(),
            Self::Snapchat(resolver) => resolver.spec(),
            Self::Threads(resolver) => resolver.spec(),
            Self::Tieba(resolver) => resolver.spec(),
            Self::Tiktok(resolver) => resolver.spec(),
            Self::Toutiao(resolver) => resolver.spec(),
            Self::Twitter(resolver) => resolver.spec(),
            Self::Weibo(resolver) => resolver.spec(),
            Self::WeixinArticle(resolver) => resolver.spec(),
            Self::WeixinChannels(resolver) => resolver.spec(),
            Self::Xhs(resolver) => resolver.spec(),
            Self::Xiaoheihe(resolver) => resolver.spec(),
            Self::Youtube(resolver) => resolver.spec(),
            Self::Zhihu(resolver) => resolver.spec(),
            Self::Zuiyou(resolver) => resolver.spec(),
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
            PlatformId::Bangumi => &["bgm.tv", "bangumi.tv", "chii.in"],
            PlatformId::Bilibili => &["bilibili.com", "bilibili.tv", "b23.tv", "bili2233.cn"],
            PlatformId::Coolapk => &["coolapk.com"],
            PlatformId::Douban => &["douban.com", "douc.cc"],
            PlatformId::Douyin => &["douyin.com", "iesdouyin.com"],
            PlatformId::Facebook => &["facebook.com", "fb.watch"],
            PlatformId::Instagram => &["instagram.com"],
            PlatformId::Jandan => &["jandan.net"],
            PlatformId::Kuaishou => &["kuaishou.com", "chenzhongtech.com"],
            PlatformId::Medium => &["medium.com"],
            PlatformId::Pipix => &["h5.pipix.com"],
            PlatformId::Snapchat => &["snapchat.com"],
            PlatformId::Threads => &["threads.com", "threads.net"],
            PlatformId::Tieba => &["tieba.baidu.com"],
            PlatformId::Tiktok => &["tiktok.com"],
            PlatformId::Toutiao => &["toutiao.com"],
            PlatformId::Twitter => &[
                "x.com",
                "twitter.com",
                "fixupx.com",
                "vxtwitter.com",
                "fxtwitter.com",
            ],
            PlatformId::Weibo => &["weibo.com", "weibo.cn"],
            PlatformId::WeixinArticle => &["mp.weixin.qq.com"],
            PlatformId::WeixinChannels => &["weixin.qq.com"],
            PlatformId::Xhs => &["xiaohongshu.com", "xhslink.com", "rednote.com"],
            PlatformId::Xiaoheihe => &["xiaoheihe.cn"],
            PlatformId::Youtube => &["youtube.com", "youtu.be"],
            PlatformId::Zhihu => &["zhihu.com"],
            PlatformId::Zuiyou => &["share.xiaochuankeji.cn", "izuiyou.com"],
        };
        util::ensure_direct_url_host(url, suffixes).is_ok()
    }

    pub fn proxy(&self) -> Option<&Url> {
        match self {
            Self::Bangumi(resolver) => resolver.proxy(),
            Self::Bilibili(resolver) => resolver.proxy(),
            Self::Coolapk(resolver) => resolver.proxy(),
            Self::Douban(resolver) => resolver.proxy(),
            Self::Douyin(resolver) => resolver.proxy(),
            Self::Facebook(resolver) => resolver.proxy(),
            Self::Instagram(resolver) => resolver.proxy(),
            Self::Jandan(resolver) => resolver.proxy(),
            Self::Kuaishou(resolver) => resolver.proxy(),
            Self::Medium(resolver) => resolver.proxy(),
            Self::Pipix(resolver) => resolver.proxy(),
            Self::Snapchat(resolver) => resolver.proxy(),
            Self::Threads(resolver) => resolver.proxy(),
            Self::Tieba(resolver) => resolver.proxy(),
            Self::Tiktok(resolver) => resolver.proxy(),
            Self::Toutiao(resolver) => resolver.proxy(),
            Self::Twitter(resolver) => resolver.proxy(),
            Self::Weibo(resolver) => resolver.proxy(),
            Self::WeixinArticle(resolver) => resolver.proxy(),
            Self::WeixinChannels(resolver) => resolver.proxy(),
            Self::Xhs(resolver) => resolver.proxy(),
            Self::Xiaoheihe(resolver) => resolver.proxy(),
            Self::Youtube(resolver) => resolver.proxy(),
            Self::Zhihu(resolver) => resolver.proxy(),
            Self::Zuiyou(resolver) => resolver.proxy(),
        }
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        match self {
            Self::Bangumi(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Bilibili(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Coolapk(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Douban(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Douyin(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Facebook(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Instagram(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Jandan(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Kuaishou(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Medium(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Pipix(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Snapchat(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Threads(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Tieba(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Tiktok(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Toutiao(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Twitter(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Weibo(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::WeixinArticle(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::WeixinChannels(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Xhs(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Xiaoheihe(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Youtube(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Zhihu(resolver) => PlatformResolver::resolve_text(resolver, input).await,
            Self::Zuiyou(resolver) => PlatformResolver::resolve_text(resolver, input).await,
        }
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        match self {
            Self::Bangumi(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Bilibili(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Coolapk(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Douban(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Douyin(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Facebook(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Instagram(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Jandan(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Kuaishou(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Medium(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Pipix(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Snapchat(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Threads(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Tieba(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Tiktok(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Toutiao(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Twitter(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Weibo(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::WeixinArticle(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::WeixinChannels(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Xhs(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Xiaoheihe(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Youtube(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Zhihu(resolver) => PlatformResolver::resolve_url(resolver, url).await,
            Self::Zuiyou(resolver) => PlatformResolver::resolve_url(resolver, url).await,
        }
    }

    pub fn as_bangumi(&self) -> Option<&BangumiResolver> {
        match self {
            Self::Bangumi(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_bilibili(&self) -> Option<&BilibiliResolver> {
        match self {
            Self::Bilibili(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_coolapk(&self) -> Option<&CoolapkResolver> {
        match self {
            Self::Coolapk(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_douban(&self) -> Option<&DoubanResolver> {
        match self {
            Self::Douban(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_douyin(&self) -> Option<&DouyinResolver> {
        match self {
            Self::Douyin(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_facebook(&self) -> Option<&FacebookResolver> {
        match self {
            Self::Facebook(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_instagram(&self) -> Option<&InstagramResolver> {
        match self {
            Self::Instagram(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_jandan(&self) -> Option<&JandanResolver> {
        match self {
            Self::Jandan(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_kuaishou(&self) -> Option<&KuaishouResolver> {
        match self {
            Self::Kuaishou(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_medium(&self) -> Option<&MediumResolver> {
        match self {
            Self::Medium(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_pipix(&self) -> Option<&PipixResolver> {
        match self {
            Self::Pipix(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_snapchat(&self) -> Option<&SnapchatResolver> {
        match self {
            Self::Snapchat(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_threads(&self) -> Option<&ThreadsResolver> {
        match self {
            Self::Threads(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_tieba(&self) -> Option<&TiebaResolver> {
        match self {
            Self::Tieba(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_tiktok(&self) -> Option<&TikTokResolver> {
        match self {
            Self::Tiktok(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_toutiao(&self) -> Option<&ToutiaoResolver> {
        match self {
            Self::Toutiao(resolver) => Some(resolver),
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

    pub fn as_weixin_article(&self) -> Option<&WeixinArticleResolver> {
        match self {
            Self::WeixinArticle(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_weixin_channels(&self) -> Option<&WeixinChannelsResolver> {
        match self {
            Self::WeixinChannels(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_xhs(&self) -> Option<&XhsResolver> {
        match self {
            Self::Xhs(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_xiaoheihe(&self) -> Option<&XiaoheiheResolver> {
        match self {
            Self::Xiaoheihe(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_youtube(&self) -> Option<&YouTubeResolver> {
        match self {
            Self::Youtube(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_zhihu(&self) -> Option<&ZhihuResolver> {
        match self {
            Self::Zhihu(resolver) => Some(resolver),
            _ => None,
        }
    }

    pub fn as_zuiyou(&self) -> Option<&ZuiyouResolver> {
        match self {
            Self::Zuiyou(resolver) => Some(resolver),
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
    fn extract_share_url_accepts_coolapk() {
        let url = extract_share_url("https://www.coolapk.com/feed/70163953?shareKey=abc")
            .expect("coolapk url should match");
        assert_eq!(url.as_str(), "https://www.coolapk.com/feed/70163953");
    }

    #[test]
    fn extract_share_url_accepts_douyin() {
        let url = extract_share_url("分享 https://v.douyin.com/q75E3VmAe6A/ 給你")
            .expect("douyin share url should match");
        assert_eq!(url.as_str(), "https://v.douyin.com/q75E3VmAe6A/");
    }

    #[test]
    fn extract_share_url_accepts_jandan() {
        let url = extract_share_url("https://www.jandan.net/p/124561?utm_source=copy")
            .expect("jandan url should match");
        assert_eq!(url.as_str(), "https://jandan.net/p/124561");
    }

    #[test]
    fn extract_share_url_accepts_pipix() {
        let url =
            extract_share_url("https://h5.pipix.com/ppx/item/7023007472809941285?app_id=1319")
                .expect("pipix url should match");
        assert_eq!(
            url.as_str(),
            "https://h5.pipix.com/ppx/item/7023007472809941285"
        );
    }

    #[test]
    fn extract_share_url_accepts_tieba() {
        let url = extract_share_url("https://tieba.baidu.com/p/9939510114?pn=2")
            .expect("tieba url should match");
        assert_eq!(url.as_str(), "https://tieba.baidu.com/p/9939510114");
    }

    #[test]
    fn extract_share_url_accepts_toutiao() {
        let url = extract_share_url("https://m.toutiao.com/article/7714217577257386559/")
            .expect("toutiao url should match");
        assert_eq!(
            url.as_str(),
            "https://www.toutiao.com/article/7714217577257386559/"
        );
    }

    #[test]
    fn extract_share_url_accepts_weibo() {
        let url = extract_share_url("https://m.weibo.cn/status/4588187286771006")
            .expect("weibo url should match");
        assert_eq!(url.as_str(), "https://weibo.com/detail/4588187286771006");
    }

    #[test]
    fn extract_share_url_accepts_weixin_article() {
        let url = extract_share_url("https://mp.weixin.qq.com/s/AbCdEf123456?scene=1")
            .expect("weixin article url should match");
        assert_eq!(url.as_str(), "https://mp.weixin.qq.com/s/AbCdEf123456");
    }

    #[test]
    fn extract_share_url_accepts_weixin_channels() {
        let url = extract_share_url("看看這個 https://weixin.qq.com/sph/AzJ7CGPYWD 不錯")
            .expect("weixin channels share url should match");
        assert_eq!(url.as_str(), "https://weixin.qq.com/sph/AzJ7CGPYWD");
    }

    #[test]
    fn extract_share_url_accepts_zuiyou() {
        let url = extract_share_url(
            "https://share.xiaochuankeji.cn/hybrid/share/post?pid=423835942&vid=1",
        )
        .expect("zuiyou url should match");
        assert_eq!(
            url.as_str(),
            "https://share.xiaochuankeji.cn/hybrid/share/post?pid=423835942"
        );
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
