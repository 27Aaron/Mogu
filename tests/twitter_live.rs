use prism::{DownloadOptions, MediaKind, PlatformId, PostKind, Prism, platforms::ParseRequest};

const NASA_TEXT: &str = "https://x.com/NASA/status/2137866262650687852";
const NASA_PHOTO: &str = "https://x.com/NASA/status/2138009661886365950";
const NASA_VIDEO: &str = "https://x.com/NASA/status/2138297002676863173";

#[tokio::test]
#[ignore = "requires network access to x.com"]
async fn resolves_live_nasa_posts() {
    let prism = Prism::new();

    let text = prism
        .parse(NASA_TEXT, &ParseRequest::default())
        .await
        .expect("text post should parse");
    assert_eq!(text.platform, PlatformId::Twitter);
    assert_eq!(text.kind, PostKind::Text);
    assert!(text.media.is_empty());
    assert_eq!(text.author.as_deref(), Some("NASA (@NASA)"));
    assert!(text.content.contains("https://x.com/i/broadcasts/"));

    let photo = prism
        .parse(NASA_PHOTO, &ParseRequest::default())
        .await
        .expect("photo post should parse");
    assert_eq!(photo.kind, PostKind::Image);
    assert_eq!(photo.media.len(), 1);
    assert_eq!(photo.media[0].kind, MediaKind::Image);
    assert!(
        photo.media[0]
            .url
            .starts_with("https://pbs.twimg.com/media/")
    );
    assert!(photo.media[0].url.ends_with("?name=orig"));

    let video = prism
        .parse(NASA_VIDEO, &ParseRequest::default())
        .await
        .expect("video post should parse");
    assert_eq!(video.kind, PostKind::Video);
    assert_eq!(video.media.len(), 1);
    assert_eq!(video.media[0].kind, MediaKind::Video);
    assert!(video.media[0].url.starts_with("https://video.twimg.com/"));
    assert!(
        video.media[0]
            .duration
            .is_some_and(|duration| duration > 90.0)
    );
    assert!(!video.media[0].backup_urls.is_empty());
}

#[tokio::test]
#[ignore = "requires network access to x.com"]
async fn resolves_live_nasa_url_forms() {
    let prism = Prism::new();
    for url in [
        "https://twitter.com/NASA/status/2138009661886365950",
        "https://x.com/i/status/2138009661886365950",
        "https://x.com/NASA/status/2138009661886365950/photo/1",
        "https://fixupx.com/NASA/status/2138009661886365950",
    ] {
        let post = prism
            .parse(url, &ParseRequest::default())
            .await
            .unwrap_or_else(|error| panic!("{url} 解析失败: {error}"));
        assert_eq!(post.kind, PostKind::Image, "{url}");
        assert_eq!(post.media.len(), 1, "{url}");
    }
}

#[tokio::test]
#[ignore = "requires network access to x.com"]
async fn downloads_live_nasa_photo() {
    let dir = tempfile::tempdir().unwrap();
    let prism = Prism::new();
    let options = DownloadOptions {
        output_dir: dir.path().to_path_buf(),
        ..DownloadOptions::default()
    };
    let result = prism
        .download(NASA_PHOTO, &ParseRequest::default(), &options, None)
        .await
        .expect("photo download should succeed");

    assert_eq!(result.media.len(), 1);
    let path = &result.media[0].path;
    assert!(path.exists());
    assert!(std::fs::metadata(path).unwrap().len() > 0);
}
