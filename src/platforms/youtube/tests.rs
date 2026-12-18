use url::Url;

use crate::{
    ContentKind, CredentialStatus, Error, MediaSourceKind, PlatformId,
    media::ytdlp::parse_info_json,
};

use super::{YouTubeResolver, extract_share_url, parse::build_post_from_ytdlp};

#[test]
fn extracts_and_cleans_youtube_urls_and_rejects_channels_and_live() {
    let watch = extract_share_url(
        "https://m.youtube.com/watch?v=dQw4w9WgXcQ&list=PL123&index=2&si=track&feature=share",
    )
    .unwrap();
    assert_eq!(
        watch.as_str(),
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PL123&index=2"
    );

    let short = extract_share_url("https://youtu.be/dQw4w9WgXcQ?si=abcdef").unwrap();
    assert_eq!(short.as_str(), "https://youtu.be/dQw4w9WgXcQ");

    let shorts = extract_share_url("https://www.youtube.com/shorts/abcDEF12345").unwrap();
    assert_eq!(shorts.path(), "/shorts/abcDEF12345");

    let music = extract_share_url("https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=1").unwrap();
    assert_eq!(
        music.as_str(),
        "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
    );

    assert!(matches!(
        extract_share_url("https://www.youtube.com/live/abc123"),
        Err(Error::UnsupportedContent(_))
    ));
    assert!(matches!(
        extract_share_url("https://www.youtube.com/@SomeChannel"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn maps_ytdlp_metadata_for_video_and_audio_only() {
    let url = Url::parse("https://www.youtube.com/watch?v=dQw4w9WgXcQ").unwrap();
    let video_json = serde_json::json!({
        "id": "dQw4w9WgXcQ",
        "title": "Demo Video",
        "description": "Demo description",
        "webpage_url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
        "thumbnail": "https://i.ytimg.com/vi/dQw4w9WgXcQ/maxresdefault.jpg",
        "duration": 212,
        "width": 1920,
        "height": 1080,
        "vcodec": "avc1.640028",
        "acodec": "mp4a.40.2"
    });
    let video = build_post_from_ytdlp(&url, parse_info_json(&video_json).unwrap()).unwrap();
    assert_eq!(video.platform, PlatformId::Youtube);
    assert_eq!(video.kind, ContentKind::Video);
    assert_eq!(
        video.primary_video().unwrap().provenance,
        MediaSourceKind::External
    );

    let audio_json = serde_json::json!({
        "id": "music123",
        "title": "Track",
        "vcodec": "none",
        "acodec": "opus",
        "duration": 180
    });
    let audio = build_post_from_ytdlp(&url, parse_info_json(&audio_json).unwrap()).unwrap();
    assert_eq!(audio.kind, ContentKind::Audio);
}

#[test]
fn resolver_debug_redacts_cookie_and_reports_credential_status() {
    let resolver = YouTubeResolver::with_cookie("SID=super-secret-value").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    let debug = format!("{resolver:?}");
    assert!(!debug.contains("super-secret-value"));
    assert!(debug.contains("has_cookie: true"));
}
