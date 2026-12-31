use prism::{DownloadOptions, MediaKind, PlatformId, PostKind, Prism, platforms::ParseRequest};

const VIDEO_URL: &str = "https://www.douyin.com/video/7615533976798727464";
const SINGLE_IMAGE_NOTE_URL: &str = "https://www.douyin.com/note/7573703172079212729";
const MULTI_IMAGE_NOTE_URL: &str = "https://www.douyin.com/note/7189938284573887799";

#[tokio::test]
#[ignore = "requires network access to douyin.com"]
async fn resolves_live_douyin_posts() {
    let prism = Prism::new();

    let video = prism
        .parse(VIDEO_URL, &ParseRequest::default())
        .await
        .expect("video post should parse");
    assert_eq!(video.platform, PlatformId::Douyin);
    assert_eq!(video.kind, PostKind::Video);
    assert_eq!(video.author.as_deref(), Some("BEC乐高实验"));
    assert_eq!(video.media.len(), 1);
    assert_eq!(video.media[0].kind, MediaKind::Video);
    assert!(
        video.media[0]
            .url
            .starts_with("https://api.amemv.com/aweme/v1/play/")
    );
    assert!(video.media[0].url.contains("ratio=default"));
    assert!(
        video.media[0]
            .backup_urls
            .iter()
            .any(|url| url.contains("ratio=1080p"))
    );
    assert!(
        video.media[0]
            .duration
            .is_some_and(|duration| duration > 150.0)
    );

    let note = prism
        .parse(SINGLE_IMAGE_NOTE_URL, &ParseRequest::default())
        .await
        .expect("single image note should parse");
    assert_eq!(note.kind, PostKind::Image);
    assert_eq!(note.media.len(), 1);
    assert_eq!(note.media[0].kind, MediaKind::Image);
    assert!(note.media[0].url.starts_with("https://"));
    assert!(note.content.contains("海豚"));

    let multi = prism
        .parse(MULTI_IMAGE_NOTE_URL, &ParseRequest::default())
        .await
        .expect("multi image note should parse");
    assert_eq!(multi.kind, PostKind::Image);
    assert_eq!(multi.media.len(), 7);
    assert!(multi.media.iter().all(|item| item.kind == MediaKind::Image));
    assert_eq!(multi.author.as_deref(), Some("阿水在画画"));
}

#[tokio::test]
#[ignore = "requires network access to douyin.com"]
async fn resolves_live_douyin_url_forms() {
    let prism = Prism::new();
    for (url, kind, media_count) in [
        (
            "https://www.iesdouyin.com/share/video/7615533976798727464/",
            PostKind::Video,
            1,
        ),
        (
            "https://www.iesdouyin.com/share/note/7189938284573887799/",
            PostKind::Image,
            7,
        ),
        (
            "https://www.douyin.com/discover?modal_id=7615533976798727464",
            PostKind::Video,
            1,
        ),
    ] {
        let post = prism
            .parse(url, &ParseRequest::default())
            .await
            .unwrap_or_else(|error| panic!("{url} 解析失败: {error}"));
        assert_eq!(post.kind, kind, "{url}");
        assert_eq!(post.media.len(), media_count, "{url}");
    }
}

#[tokio::test]
#[ignore = "requires network access to douyin.com"]
async fn downloads_live_douyin_media() {
    let dir = tempfile::tempdir().unwrap();
    let prism = Prism::new();
    let options = DownloadOptions {
        output_dir: dir.path().to_path_buf(),
        ..DownloadOptions::default()
    };

    let note = prism
        .download(
            SINGLE_IMAGE_NOTE_URL,
            &ParseRequest::default(),
            &options,
            None,
        )
        .await
        .expect("note image download should succeed");
    assert_eq!(note.media.len(), 1);
    assert!(note.media[0].path.exists());
    assert!(std::fs::metadata(&note.media[0].path).unwrap().len() > 0);

    let video = prism
        .download(
            "https://www.douyin.com/video/7451452004053880105",
            &ParseRequest::default(),
            &options,
            None,
        )
        .await
        .expect("video download should succeed");
    assert_eq!(video.media.len(), 1);
    assert!(video.media[0].path.exists());
    assert!(std::fs::metadata(&video.media[0].path).unwrap().len() > 100_000);
}
