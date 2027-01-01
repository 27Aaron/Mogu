use prism::{
    DownloadOptions, MediaKind, PlatformId, PostKind, Prism,
    platforms::{
        ParseRequest,
        bilibili::{
            api::{fetch_buvid, fetch_playurl, fetch_video_view},
            parse::{build_video_post, parse_view},
        },
    },
};

const VIDEO_BV: &str = "https://www.bilibili.com/video/BV1R6NFzXE1H";
const OPUS_URL: &str = "https://www.bilibili.com/opus/1283104301977174032";
const AUDIO_URL: &str = "https://www.bilibili.com/audio/au2854883";

#[tokio::test]
#[ignore = "requires network access to bilibili.com"]
async fn resolves_live_bilibili_content() {
    let prism = Prism::new();

    let video = prism
        .parse(VIDEO_BV, &ParseRequest::default())
        .await
        .expect("video should parse");
    assert_eq!(video.platform, PlatformId::Bilibili);
    assert_eq!(video.kind, PostKind::Video);
    assert_eq!(video.author.as_deref(), Some("差评君"));
    assert!(video.title.contains("差评君"));
    assert_eq!(video.media.len(), 1);
    assert_eq!(video.media[0].kind, MediaKind::Video);
    assert!(video.media[0].url.starts_with("https://"));
    assert!(video.media[0].url.contains("bilivideo.com"));
    assert!(
        video.media[0]
            .duration
            .is_some_and(|duration| duration > 400.0)
    );
    assert!(!video.media[0].backup_urls.is_empty());

    let opus = prism
        .parse(OPUS_URL, &ParseRequest::default())
        .await
        .expect("opus should parse");
    assert_eq!(opus.kind, PostKind::Image);
    assert_eq!(opus.author.as_deref(), Some("jubeat音乐魔方"));
    assert!(opus.title.contains("2026年度报告"));
    assert_eq!(opus.media.len(), 18);
    assert!(
        opus.media
            .iter()
            .all(|item| item.url.starts_with("https://") && item.url.contains("hdslb.com"))
    );

    let audio = prism
        .parse(AUDIO_URL, &ParseRequest::default())
        .await
        .expect("audio should parse");
    assert_eq!(audio.kind, PostKind::Music);
    assert_eq!(audio.title, "残 酷 月 光");
    assert_eq!(audio.author.as_deref(), Some("稚弥Kori"));
    assert_eq!(audio.media.len(), 1);
    assert_eq!(audio.media[0].kind, MediaKind::Audio);
    assert!(audio.media[0].url.starts_with("https://"));
    assert_eq!(audio.media[0].duration, Some(200.0));
}

#[tokio::test]
#[ignore = "requires network access to bilibili.com"]
async fn resolves_live_bilibili_url_forms() {
    let prism = Prism::new();
    for url in [
        "https://m.bilibili.com/video/BV1R6NFzXE1H?spm_id_from=333.999",
        "https://www.bilibili.com/video/av116203896969970",
        "https://www.bilibili.com/en/video/BV1R6NFzXE1H/",
        "BV1R6NFzXE1H",
    ] {
        let post = prism
            .parse(url, &ParseRequest::default())
            .await
            .unwrap_or_else(|error| panic!("{url} 解析失败: {error}"));
        assert_eq!(post.kind, PostKind::Video, "{url}");
        assert_eq!(post.media.len(), 1, "{url}");
        assert_eq!(post.id, "BV1R6NFzXE1H", "{url}");
    }
}

#[tokio::test]
#[ignore = "requires network access to bilibili.com"]
async fn downloads_live_bilibili_media() {
    let dir = tempfile::tempdir().unwrap();
    let prism = Prism::new();
    let options = DownloadOptions {
        output_dir: dir.path().to_path_buf(),
        ..DownloadOptions::default()
    };

    let audio = prism
        .download(AUDIO_URL, &ParseRequest::default(), &options, None)
        .await
        .expect("audio download should succeed");
    assert_eq!(audio.media.len(), 1);
    assert!(audio.media[0].path.exists());
    assert!(std::fs::metadata(&audio.media[0].path).unwrap().len() > 10_000);

    let video = prism
        .download(VIDEO_BV, &ParseRequest::default(), &options, None)
        .await
        .expect("video download should succeed");
    assert_eq!(video.media.len(), 1);
    assert!(video.media[0].path.exists());
    assert!(std::fs::metadata(&video.media[0].path).unwrap().len() > 100_000);
}

#[tokio::test]
#[ignore = "requires network access to bilibili.com"]
async fn downloads_live_bilibili_dash_with_merge() {
    let dir = tempfile::tempdir().unwrap();
    let prism = Prism::new();
    let platform = prism
        .platform(PlatformId::Bilibili)
        .expect("bilibili platform should be registered");
    let client = prism::http::api_client(None).unwrap();

    let bvid = "BV1R6NFzXE1H";
    let view = fetch_video_view(&client, bvid, None).await.unwrap();
    let metadata = parse_view(&view, None).unwrap();
    let buvid = fetch_buvid(&client).await.unwrap();
    let dash = fetch_playurl(&client, bvid, metadata.cid, None, &buvid, 4048)
        .await
        .unwrap();
    let post = build_video_post(
        metadata,
        None,
        Some(&dash),
        "https://www.bilibili.com/video/BV1R6NFzXE1H",
    )
    .unwrap();
    assert_eq!(post.media.len(), 1);
    assert!(post.media[0].audio_url.is_some());

    let options = DownloadOptions {
        output_dir: dir.path().to_path_buf(),
        ..DownloadOptions::default()
    };
    let result = prism::download::download_post(&post, platform, &options, None)
        .await
        .expect("DASH download and merge should succeed");
    let path = &result.media[0].path;
    assert!(path.exists());
    assert_eq!(
        path.extension().and_then(|value| value.to_str()),
        Some("mp4")
    );
    assert!(std::fs::metadata(path).unwrap().len() > 100_000);

    for entry in std::fs::read_dir(&result.output_dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.ends_with(".m4s") && !name.ends_with(".m4a"), "{name}");
    }
}

#[tokio::test]
#[ignore = "requires network access to bilibili.com"]
async fn starts_live_bilibili_qr_login() {
    use prism::platforms::bilibili::login::{QrPollStatus, poll_web_qr_login, start_web_qr_login};

    let session = start_web_qr_login()
        .await
        .expect("QR login session should start");
    assert!(matches!(
        session.payload(),
        prism::auth::QrPayload::Url(url) if url.starts_with("https://")
    ));
    let status = poll_web_qr_login(&session)
        .await
        .expect("first QR poll should succeed");
    assert!(matches!(status, QrPollStatus::WaitingScan));
}
