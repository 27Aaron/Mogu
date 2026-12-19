use serde_json::Value;
use url::Url;

use crate::{
    ContentKind, CredentialStatus, Error, MediaSourceKind, PlatformId,
    media::ytdlp::parse_info_json,
};

use super::{YouTubeResolver, extract_share_url, parse::build_post_from_ytdlp};

const VIDEO_FIXTURE: &str = include_str!("../../../tests/fixtures/youtube/ytdlp_video.json");
const AUDIO_FIXTURE: &str = include_str!("../../../tests/fixtures/youtube/ytdlp_audio.json");
const LIVE_FIXTURE: &str = include_str!("../../../tests/fixtures/youtube/ytdlp_live.json");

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
fn maps_video_audio_and_live_fixtures() {
    let url = Url::parse("https://www.youtube.com/watch?v=dQw4w9WgXcQ").unwrap();
    let video_json: Value = serde_json::from_str(VIDEO_FIXTURE).unwrap();
    let video = build_post_from_ytdlp(&url, parse_info_json(&video_json).unwrap()).unwrap();
    assert_eq!(video.platform, PlatformId::Youtube);
    assert_eq!(video.kind, ContentKind::Video);
    let primary = video.primary_video().unwrap();
    assert_eq!(primary.provenance, MediaSourceKind::External);
    assert_eq!(primary.width, Some(3840));
    assert_eq!(primary.duration_secs, Some(212));

    let audio_json: Value = serde_json::from_str(AUDIO_FIXTURE).unwrap();
    let audio = build_post_from_ytdlp(&url, parse_info_json(&audio_json).unwrap()).unwrap();
    assert_eq!(audio.kind, ContentKind::Audio);
    assert!(audio.cover_url.is_some());

    let live_json: Value = serde_json::from_str(LIVE_FIXTURE).unwrap();
    assert!(matches!(
        build_post_from_ytdlp(&url, parse_info_json(&live_json).unwrap()),
        Err(Error::UnsupportedContent(_))
    ));
}

#[test]
fn resolver_debug_redacts_cookie_and_reports_credential_status() {
    let resolver = YouTubeResolver::with_cookie("SID=super-secret-value").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    let debug = format!("{resolver:?}");
    assert!(!debug.contains("super-secret-value"));
    assert!(debug.contains("has_cookie: true"));
}

#[test]
fn ignores_unreviewed_ytdlp_webpage_url() {
    let url = Url::parse("https://www.youtube.com/watch?v=dQw4w9WgXcQ").unwrap();
    let mut video_json: Value = serde_json::from_str(VIDEO_FIXTURE).unwrap();
    video_json["webpage_url"] = Value::String("https://attacker.example/watch?v=evil".into());
    let post = build_post_from_ytdlp(&url, parse_info_json(&video_json).unwrap()).unwrap();
    assert_eq!(post.canonical_url, url);
    assert_eq!(post.primary_video().unwrap().url, url);
}
