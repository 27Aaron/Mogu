use std::path::PathBuf;

use tracing::Instrument;
use url::Url;

use crate::{
    Error, ResolvedPost, Result,
    media::{DEFAULT_REQUEST_TIMEOUT, MediaDownloader},
    platforms::{
        self, BangumiResolver, BilibiliResolver, CoolapkResolver, DoubanResolver, DouyinResolver,
        FacebookResolver, InstagramResolver, JandanResolver, KuaishouResolver, MediumResolver,
        PipixResolver, Platform, SnapchatResolver, ThreadsResolver, TiebaResolver, TikTokResolver,
        ToutiaoResolver, TwitterResolver, WeiboResolver, WeixinArticleResolver,
        WeixinChannelsResolver, XhsResolver, XiaoheiheResolver, YouTubeResolver, ZhihuResolver,
        ZuiyouResolver,
    },
};

/// Routes links through registered platform resolvers.
#[derive(Debug, Clone)]
pub struct Mogu {
    platforms: Vec<Platform>,
}

/// Configures resolver registration and order.
#[derive(Debug, Default)]
pub struct MoguBuilder {
    platforms: Vec<Platform>,
}

impl MoguBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bangumi(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Bangumi(BangumiResolver::new()?));
        Ok(self)
    }

    /// Registers anonymous Bilibili resolution.
    pub fn bilibili(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Bilibili(BilibiliResolver::new()?));
        Ok(self)
    }

    /// Registers Bilibili with a Cookie header.
    pub fn bilibili_with_cookie(mut self, cookie: impl Into<String>) -> Result<Self> {
        self.platforms
            .push(Platform::Bilibili(BilibiliResolver::with_cookie(cookie)?));
        Ok(self)
    }

    /// Registers anonymous Coolapk resolution.
    pub fn coolapk(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Coolapk(CoolapkResolver::new()?));
        Ok(self)
    }

    pub fn douban(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Douban(DoubanResolver::new()?));
        Ok(self)
    }

    pub fn douyin(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Douyin(DouyinResolver::new()?));
        Ok(self)
    }

    pub fn facebook(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Facebook(FacebookResolver::new()?));
        Ok(self)
    }

    pub fn instagram(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Instagram(InstagramResolver::new()?));
        Ok(self)
    }

    pub fn instagram_with_cookie(mut self, cookie: impl Into<String>) -> Result<Self> {
        self.platforms
            .push(Platform::Instagram(InstagramResolver::with_cookie(cookie)?));
        Ok(self)
    }

    /// Registers anonymous Jandan resolution.
    pub fn jandan(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Jandan(JandanResolver::new()?));
        Ok(self)
    }

    pub fn kuaishou(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Kuaishou(KuaishouResolver::new()?));
        Ok(self)
    }

    pub fn medium(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Medium(MediumResolver::new()?));
        Ok(self)
    }

    /// Registers anonymous Pipix resolution.
    pub fn pipix(mut self) -> Result<Self> {
        self.platforms.push(Platform::Pipix(PipixResolver::new()?));
        Ok(self)
    }

    pub fn snapchat(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Snapchat(SnapchatResolver::new()?));
        Ok(self)
    }

    pub fn threads(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Threads(ThreadsResolver::new()?));
        Ok(self)
    }

    /// Registers anonymous Tieba resolution.
    pub fn tieba(mut self) -> Result<Self> {
        self.platforms.push(Platform::Tieba(TiebaResolver::new()?));
        Ok(self)
    }

    pub fn tiktok(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Tiktok(TikTokResolver::new()?));
        Ok(self)
    }

    pub fn platform(mut self, platform: Platform) -> Self {
        self.platforms.push(platform);
        self
    }

    /// Registers anonymous Toutiao resolution.
    pub fn toutiao(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Toutiao(ToutiaoResolver::new()?));
        Ok(self)
    }

    pub fn twitter(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Twitter(TwitterResolver::new()?));
        Ok(self)
    }

    /// Registers anonymous Weibo resolution.
    pub fn weibo(mut self) -> Result<Self> {
        self.platforms.push(Platform::Weibo(WeiboResolver::new()?));
        Ok(self)
    }

    /// Registers anonymous Weixin Official Account article resolution.
    pub fn weixin_article(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::WeixinArticle(WeixinArticleResolver::new()?));
        Ok(self)
    }

    pub fn weixin_channels(mut self, yuanbao_cookie: impl Into<String>) -> Result<Self> {
        self.platforms
            .push(Platform::WeixinChannels(WeixinChannelsResolver::new(
                yuanbao_cookie,
            )?));
        Ok(self)
    }

    pub fn xhs(mut self) -> Result<Self> {
        self.platforms.push(Platform::Xhs(XhsResolver::new()?));
        Ok(self)
    }

    pub fn xhs_with_cookie(mut self, cookie: impl Into<String>) -> Result<Self> {
        self.platforms
            .push(Platform::Xhs(XhsResolver::with_cookie(cookie)?));
        Ok(self)
    }

    pub fn xiaoheihe(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Xiaoheihe(XiaoheiheResolver::new()?));
        Ok(self)
    }

    pub fn youtube(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Youtube(YouTubeResolver::new()?));
        Ok(self)
    }

    pub fn youtube_with_cookie(mut self, cookie: impl Into<String>) -> Result<Self> {
        self.platforms
            .push(Platform::Youtube(YouTubeResolver::with_cookie(cookie)?));
        Ok(self)
    }

    /// Requires `ZHIHU_COOKIE` containing `d_c0` at resolve time.
    pub fn zhihu(mut self) -> Result<Self> {
        self.platforms.push(Platform::Zhihu(ZhihuResolver::new()?));
        Ok(self)
    }

    pub fn zhihu_with_cookie(mut self, cookie: impl Into<String>) -> Result<Self> {
        self.platforms
            .push(Platform::Zhihu(ZhihuResolver::with_cookie(cookie)?));
        Ok(self)
    }

    /// Registers anonymous Zuiyou resolution.
    pub fn zuiyou(mut self) -> Result<Self> {
        self.platforms
            .push(Platform::Zuiyou(ZuiyouResolver::new()?));
        Ok(self)
    }

    pub fn build(self) -> Result<Mogu> {
        if self.platforms.is_empty() {
            return Err(Error::Config(crate::i18n::t("hub.min_one_platform").into()));
        }
        Ok(Mogu {
            platforms: self.platforms,
        })
    }
}

impl Mogu {
    /// Registers all platforms in [`crate::PlatformId::ALL`] order.
    pub fn new(yuanbao_cookie: impl Into<String>) -> Result<Self> {
        Self::builder()
            .bangumi()?
            .bilibili()?
            .coolapk()?
            .douban()?
            .douyin()?
            .facebook()?
            .instagram()?
            .jandan()?
            .kuaishou()?
            .medium()?
            .pipix()?
            .snapchat()?
            .threads()?
            .tieba()?
            .tiktok()?
            .toutiao()?
            .twitter()?
            .weibo()?
            .weixin_article()?
            .weixin_channels(yuanbao_cookie)?
            .xhs()?
            .xiaoheihe()?
            .youtube()?
            .zhihu()?
            .zuiyou()?
            .build()
    }

    pub fn builder() -> MoguBuilder {
        MoguBuilder::new()
    }

    pub fn extract_share_url(input: &str) -> Result<Url> {
        platforms::extract_share_url(input)
    }

    pub fn matching_platform_id(&self, input: &str) -> Result<crate::PlatformId> {
        self.matching_platform(input)
            .map(|(platform, _)| platform.platform_id())
    }

    pub fn canonical_url(&self, input: &str) -> Result<Url> {
        self.matching_platform(input).map(|(_, url)| url)
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let span = tracing::info_span!("mogu.resolve_text");
        async move {
            let (platform, _) = self.matching_platform(input)?;
            let spec = platform.spec();
            let id = platform.platform_id().as_str();
            let mut post = platform
                .resolve_text(input)
                .instrument(tracing::info_span!("platform.resolve", platform = id))
                .await?;
            crate::media::enrich_missing_size_hints_with_proxy(
                &mut post,
                spec.reviewed_media_hosts(),
                spec.download_identity(),
                platform.proxy(),
            )
            .instrument(tracing::info_span!("media.probe_size", platform = id))
            .await;
            Ok(post)
        }
        .instrument(span)
        .await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        let span = tracing::info_span!("mogu.resolve_url");
        async move {
            let (platform, _) = self.matching_platform_for_url(url)?;
            let spec = platform.spec();
            let id = platform.platform_id().as_str();
            let mut post = platform
                .resolve_url(url)
                .instrument(tracing::info_span!("platform.resolve", platform = id))
                .await?;
            crate::media::enrich_missing_size_hints_with_proxy(
                &mut post,
                spec.reviewed_media_hosts(),
                spec.download_identity(),
                platform.proxy(),
            )
            .instrument(tracing::info_span!("media.probe_size", platform = id))
            .await;
            Ok(post)
        }
        .instrument(span)
        .await
    }

    fn matching_platform(&self, input: &str) -> Result<(&Platform, Url)> {
        for platform in &self.platforms {
            match platform.extract_share_url(input) {
                Ok(url) => return Ok((platform, url)),
                Err(Error::UnsupportedUrl) => {}
                Err(error) => return Err(error),
            }
        }
        Err(Error::UnsupportedUrl)
    }

    fn matching_platform_for_url(&self, url: &Url) -> Result<(&Platform, Url)> {
        for platform in &self.platforms {
            if !platform.accepts_direct_url_host(url) {
                continue;
            }
            match platform.extract_share_url(url.as_str()) {
                Ok(canonical) => return Ok((platform, canonical)),
                Err(Error::UnsupportedUrl) => {}
                Err(error) => return Err(error),
            }
        }
        Err(Error::UnsupportedUrl)
    }

    pub fn bangumi(&self) -> Option<&BangumiResolver> {
        self.platforms.iter().find_map(Platform::as_bangumi)
    }

    pub fn bilibili(&self) -> Option<&BilibiliResolver> {
        self.platforms.iter().find_map(Platform::as_bilibili)
    }

    pub fn coolapk(&self) -> Option<&CoolapkResolver> {
        self.platforms.iter().find_map(Platform::as_coolapk)
    }

    pub fn douban(&self) -> Option<&DoubanResolver> {
        self.platforms.iter().find_map(Platform::as_douban)
    }

    pub fn douyin(&self) -> Option<&DouyinResolver> {
        self.platforms.iter().find_map(Platform::as_douyin)
    }

    pub fn facebook(&self) -> Option<&FacebookResolver> {
        self.platforms.iter().find_map(Platform::as_facebook)
    }

    pub fn instagram(&self) -> Option<&InstagramResolver> {
        self.platforms.iter().find_map(Platform::as_instagram)
    }

    pub fn jandan(&self) -> Option<&JandanResolver> {
        self.platforms.iter().find_map(Platform::as_jandan)
    }

    pub fn kuaishou(&self) -> Option<&KuaishouResolver> {
        self.platforms.iter().find_map(Platform::as_kuaishou)
    }

    pub fn medium(&self) -> Option<&MediumResolver> {
        self.platforms.iter().find_map(Platform::as_medium)
    }

    pub fn pipix(&self) -> Option<&PipixResolver> {
        self.platforms.iter().find_map(Platform::as_pipix)
    }

    pub fn snapchat(&self) -> Option<&SnapchatResolver> {
        self.platforms.iter().find_map(Platform::as_snapchat)
    }

    pub fn threads(&self) -> Option<&ThreadsResolver> {
        self.platforms.iter().find_map(Platform::as_threads)
    }

    pub fn tieba(&self) -> Option<&TiebaResolver> {
        self.platforms.iter().find_map(Platform::as_tieba)
    }

    pub fn tiktok(&self) -> Option<&TikTokResolver> {
        self.platforms.iter().find_map(Platform::as_tiktok)
    }

    pub fn toutiao(&self) -> Option<&ToutiaoResolver> {
        self.platforms.iter().find_map(Platform::as_toutiao)
    }

    pub fn twitter(&self) -> Option<&TwitterResolver> {
        self.platforms.iter().find_map(Platform::as_twitter)
    }

    pub fn weibo(&self) -> Option<&WeiboResolver> {
        self.platforms.iter().find_map(Platform::as_weibo)
    }

    pub fn weixin_article(&self) -> Option<&WeixinArticleResolver> {
        self.platforms.iter().find_map(Platform::as_weixin_article)
    }

    pub fn weixin_channels(&self) -> Option<&WeixinChannelsResolver> {
        self.platforms.iter().find_map(Platform::as_weixin_channels)
    }

    pub fn xhs(&self) -> Option<&XhsResolver> {
        self.platforms.iter().find_map(Platform::as_xhs)
    }

    pub fn xiaoheihe(&self) -> Option<&XiaoheiheResolver> {
        self.platforms.iter().find_map(Platform::as_xiaoheihe)
    }

    pub fn youtube(&self) -> Option<&YouTubeResolver> {
        self.platforms.iter().find_map(Platform::as_youtube)
    }

    pub fn zhihu(&self) -> Option<&ZhihuResolver> {
        self.platforms.iter().find_map(Platform::as_zhihu)
    }

    pub fn zuiyou(&self) -> Option<&ZuiyouResolver> {
        self.platforms.iter().find_map(Platform::as_zuiyou)
    }

    pub fn platforms(&self) -> &[Platform] {
        &self.platforms
    }

    /// Creates a downloader scoped to the post's platform and file stem.
    pub fn media_downloader_for(
        &self,
        post: &ResolvedPost,
        workspace_dir: impl Into<PathBuf>,
    ) -> Result<MediaDownloader> {
        self.media_downloader_for_with_proxy(post, workspace_dir, None)
    }

    /// Creates a downloader scoped to the post's platform, file stem, and optional proxy.
    pub fn media_downloader_for_with_proxy(
        &self,
        post: &ResolvedPost,
        workspace_dir: impl Into<PathBuf>,
        proxy: Option<Url>,
    ) -> Result<MediaDownloader> {
        let spec = platforms::platform_spec(post.platform);
        Ok(MediaDownloader::with_options(
            workspace_dir,
            spec.reviewed_media_hosts().iter().copied(),
            DEFAULT_REQUEST_TIMEOUT,
            spec.download_identity(),
        )?
        .with_decryptor(spec.decrypt())
        .with_file_stem(post.download_file_stem())
        .with_proxy(proxy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_requires_at_least_one_platform() {
        let err = Mogu::builder().build().unwrap_err();
        assert!(matches!(err, Error::Config(_)));
    }

    #[test]
    fn builder_can_register_douyin_only() {
        let hub = Mogu::builder().douyin().unwrap().build().unwrap();
        assert!(hub.weixin_channels().is_none());
        assert!(hub.douyin().is_some());
        assert_eq!(hub.platforms().len(), 1);
    }

    #[test]
    fn new_registers_every_default_platform_in_order() {
        let hub = Mogu::new("hy_user=test; token=test").unwrap();
        assert!(hub.bangumi().is_some());
        assert!(hub.bilibili().is_some());
        assert!(hub.coolapk().is_some());
        assert!(hub.douban().is_some());
        assert!(hub.douyin().is_some());
        assert!(hub.facebook().is_some());
        assert!(hub.instagram().is_some());
        assert!(hub.jandan().is_some());
        assert!(hub.kuaishou().is_some());
        assert!(hub.medium().is_some());
        assert!(hub.pipix().is_some());
        assert!(hub.snapchat().is_some());
        assert!(hub.threads().is_some());
        assert!(hub.tieba().is_some());
        assert!(hub.tiktok().is_some());
        assert!(hub.toutiao().is_some());
        assert!(hub.twitter().is_some());
        assert!(hub.weibo().is_some());
        assert!(hub.weixin_article().is_some());
        assert!(hub.weixin_channels().is_some());
        assert!(hub.xhs().is_some());
        assert!(hub.xiaoheihe().is_some());
        assert!(hub.youtube().is_some());
        assert!(hub.zhihu().is_some());
        assert!(hub.zuiyou().is_some());
        assert_eq!(
            hub.platforms()
                .iter()
                .map(Platform::platform_id)
                .collect::<Vec<_>>(),
            crate::PlatformId::ALL
        );
    }

    #[test]
    fn media_downloader_for_selects_platform_allowlist() {
        use url::Url;

        use crate::model::{MediaSource, MediaSourceKind, ResolvedPost, VideoCodec};

        let kit = Mogu::builder().douyin().unwrap().build().unwrap();
        let post = ResolvedPost::new_video(
            crate::PlatformId::Douyin,
            "7661946724177829115",
            Url::parse("https://www.douyin.com/video/7661946724177829115").unwrap(),
            None,
            None,
            MediaSource {
                url: Url::parse("https://aweme.snssdk.com/play").unwrap(),
                codec: VideoCodec::Unknown,
                provenance: MediaSourceKind::Direct,
                width: None,
                height: None,
                size_hint: None,
                decode_key: None,
                label: None,
                bitrate_bps: None,
                duration_secs: None,
                thumb_url: None,
            },
            Vec::new(),
        );
        let downloader = kit.media_downloader_for(&post, "/tmp/mogu-test").unwrap();
        assert!(
            downloader
                .allowed_hosts()
                .iter()
                .any(|h| { h.contains("douyin") || h.contains("snssdk") || h.starts_with('.') })
        );
        assert_eq!(downloader.file_stem(), Some("Douyin_7661946724177829115"));
    }

    #[test]
    fn matching_platform_routes_using_registered_resolvers() {
        let kit = Mogu::builder().bilibili().unwrap().build().unwrap();
        let (platform, url) = kit
            .matching_platform("看看 https://www.bilibili.com/video/BV1GJ411x7h7?utm_source=chat")
            .expect("Bilibili match");

        assert_eq!(platform.platform_id(), crate::PlatformId::Bilibili);
        assert_eq!(url.as_str(), "https://www.bilibili.com/video/BV1GJ411x7h7");
    }

    #[test]
    fn matching_platform_for_url_ignores_embedded_query_urls() {
        let kit = Mogu::builder()
            .bilibili()
            .unwrap()
            .douyin()
            .unwrap()
            .build()
            .unwrap();
        let douyin_with_bili_ref = Url::parse(
            "https://www.douyin.com/video/7661946724177829115?ref=https://www.bilibili.com/video/BV1GJ411x7h7",
        )
        .unwrap();
        let (platform, _) = kit
            .matching_platform_for_url(&douyin_with_bili_ref)
            .expect("should match Douyin by outer host");
        assert_eq!(platform.platform_id(), crate::PlatformId::Douyin);

        let evil_smuggle =
            Url::parse("https://evil.example/?u=https://www.bilibili.com/video/BV1GJ411x7h7")
                .unwrap();
        assert!(matches!(
            kit.matching_platform_for_url(&evil_smuggle),
            Err(Error::UnsupportedUrl)
        ));
    }
}
