use prism::{DownloadOptions, MediaKind, PlatformId, PostKind, Prism, platforms::ParseRequest};

const VIDEO_URL: &str = "https://weixin.qq.com/sph/AsY73ArUoY";
const PREVIEW_URL: &str = "https://channels.weixin.qq.com/finder-preview/pages/sph?id=AsY73ArUoY";

fn config() -> prism::config::PlatformConfig {
    prism::config::load_default_for(Some(PlatformId::WechatChannels)).unwrap_or_default()
}

fn request(cfg: &prism::config::PlatformConfig) -> ParseRequest {
    let cookie = std::env::var("PRISM_WECHAT_CHANNELS_COOKIE")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .or_else(|| cfg.cookie.clone());
    ParseRequest {
        proxy: cfg.parse_proxy.clone(),
        cookie,
    }
}

#[tokio::test]
#[ignore = "requires network access and a Tencent Yuanbao cookie"]
async fn resolves_live_wechat_channels_video() {
    let cfg = config();
    let prism = Prism::new();
    let post = prism
        .parse(VIDEO_URL, &request(&cfg))
        .await
        .expect("video post should parse");

    assert_eq!(post.platform, PlatformId::WechatChannels);
    assert_eq!(post.kind, PostKind::Video);
    assert!(!post.id.is_empty());
    assert!(!post.content.is_empty());
    assert!(post.author.as_deref().is_some_and(|a| !a.is_empty()));
    assert_eq!(post.raw_url, VIDEO_URL);
    assert_eq!(post.media.len(), 1);

    let media = &post.media[0];
    assert_eq!(media.kind, MediaKind::Video);
    assert!(media.url.starts_with("https://finder.video.qq.com/"));
    assert!(
        media
            .thumb_url
            .as_deref()
            .is_some_and(|u| u.starts_with("https://finder.video.qq.com/"))
    );
}

#[tokio::test]
#[ignore = "requires network access and a Tencent Yuanbao cookie"]
async fn resolves_live_wechat_channels_url_forms() {
    let cfg = config();
    let prism = Prism::new();
    let post = prism
        .parse(PREVIEW_URL, &request(&cfg))
        .await
        .expect("preview page URL should parse");
    assert_eq!(post.platform, PlatformId::WechatChannels);
    assert_eq!(post.kind, PostKind::Video);
    assert_eq!(post.raw_url, VIDEO_URL);
    assert_eq!(post.media.len(), 1);
}

#[tokio::test]
#[ignore = "requires network access and a Tencent Yuanbao cookie"]
async fn downloads_live_wechat_channels_media() {
    let cfg = config();
    let dir = tempfile::tempdir().unwrap();
    let prism = Prism::new();
    let options = DownloadOptions {
        output_dir: dir.path().to_path_buf(),
        proxy: cfg.download_proxy.clone(),
        ..DownloadOptions::default()
    };

    let result = prism
        .download(VIDEO_URL, &request(&cfg), &options, None)
        .await
        .expect("video download should succeed");
    assert_eq!(result.media.len(), 1);
    assert!(result.media[0].path.exists());
    assert!(std::fs::metadata(&result.media[0].path).unwrap().len() > 100_000);
}
