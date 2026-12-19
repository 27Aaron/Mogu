use serde_json::Value;
use url::Url;

use crate::{ContentKind, Error, MediaSourceKind, PlatformId, media::ytdlp::parse_info_json};

use super::{extract_share_url, parse::build_post_from_ytdlp};

const VIDEO_FIXTURE: &str = include_str!("../../../tests/fixtures/facebook/ytdlp_video.json");
const LIVE_FIXTURE: &str = include_str!("../../../tests/fixtures/facebook/ytdlp_live.json");

#[test]
fn extracts_supported_facebook_video_reel_and_watch_urls() {
    let watch =
        extract_share_url("https://www.facebook.com/watch/?v=1844326546602088&utm_source=test")
            .unwrap();
    assert_eq!(
        watch.as_str(),
        "https://www.facebook.com/watch/?v=1844326546602088"
    );

    let reel = extract_share_url("https://www.facebook.com/reel/987654321?fs=e").unwrap();
    assert_eq!(reel.as_str(), "https://www.facebook.com/reel/987654321");

    let share = extract_share_url("https://www.facebook.com/share/r/AbCdEf123/").unwrap();
    assert_eq!(share.path(), "/share/r/AbCdEf123/");

    let videos = extract_share_url(
        "https://www.facebook.com/100044325435235/videos/1844326546602088/?__so__=discover",
    )
    .unwrap();
    assert_eq!(videos.path(), "/100044325435235/videos/1844326546602088/");

    let fb_watch = extract_share_url("https://fb.watch/abcDEF123/").unwrap();
    assert_eq!(fb_watch.as_str(), "https://fb.watch/abcDEF123/");
}

#[test]
fn rejects_unsupported_facebook_paths() {
    for raw in [
        "https://www.facebook.com/Meta/posts/12345",
        "https://www.facebook.com/watch/",
        "https://example.com/reel/12345",
    ] {
        assert!(
            matches!(extract_share_url(raw), Err(Error::UnsupportedUrl)),
            "{raw}"
        );
    }
}

#[test]
fn maps_video_fixture_and_rejects_live_streams() {
    let url =
        Url::parse("https://www.facebook.com/100044325435235/videos/1844326546602088/").unwrap();
    let sample: Value = serde_json::from_str(VIDEO_FIXTURE).unwrap();
    let info = parse_info_json(&sample).unwrap();
    let post = build_post_from_ytdlp(&url, info).unwrap();
    assert_eq!(post.platform, PlatformId::Facebook);
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(post.post_id, "1844326546602088");
    let primary = post.primary_video().unwrap();
    assert_eq!(primary.provenance, MediaSourceKind::External);
    assert_eq!(primary.duration_secs, Some(185));
    assert_eq!(primary.width, Some(1920));
    assert!(post.cover_url.is_some());

    let live_val: Value = serde_json::from_str(LIVE_FIXTURE).unwrap();
    let live = parse_info_json(&live_val).unwrap();
    assert!(matches!(
        build_post_from_ytdlp(&url, live),
        Err(Error::UnsupportedContent(_))
    ));
}
