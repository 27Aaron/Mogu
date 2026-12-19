use serde_json::Value;
use url::Url;

use crate::{ContentKind, Error, MediaSourceKind, PlatformId, media::ytdlp::parse_info_json};

use super::{extract_share_url, parse::build_post_from_ytdlp};

const SPOTLIGHT_FIXTURE: &str =
    include_str!("../../../tests/fixtures/snapchat/ytdlp_spotlight.json");
const LIVE_FIXTURE: &str = include_str!("../../../tests/fixtures/snapchat/ytdlp_live.json");

#[test]
fn extracts_spotlight_direct_and_user_urls() {
    let user_spotlight = extract_share_url(
        "https://www.snapchat.com/@creator.name/spotlight/W7_EDlXWTBiXAEEniNoMPwAAY",
    )
    .unwrap();
    assert_eq!(
        user_spotlight.as_str(),
        "https://www.snapchat.com/@creator.name/spotlight/W7_EDlXWTBiXAEEniNoMPwAAY"
    );

    let direct_spotlight = extract_share_url(
        "https://www.snapchat.com/spotlight/W7_EDlXWTBiXAEEniNoMPwAAY?share_id=xyz",
    )
    .unwrap();
    assert_eq!(
        direct_spotlight.as_str(),
        "https://www.snapchat.com/spotlight/W7_EDlXWTBiXAEEniNoMPwAAY"
    );

    let post = extract_share_url("https://snapchat.com/@creator/abc123?utm_source=share").unwrap();
    assert_eq!(post.as_str(), "https://snapchat.com/@creator/abc123");

    for bad in [
        "https://www.snapchat.com/add/someone",
        "https://www.snapchat.com/spotlight",
        "https://example.com/@user/spotlight/123",
    ] {
        assert!(
            matches!(extract_share_url(bad), Err(Error::UnsupportedUrl)),
            "{bad}"
        );
    }
}

#[test]
fn maps_spotlight_fixture_and_rejects_live() {
    let url = Url::parse("https://www.snapchat.com/spotlight/W7_EDlXWTBiXAEEniNoMPwAAY").unwrap();
    let sample: Value = serde_json::from_str(SPOTLIGHT_FIXTURE).unwrap();
    let post = build_post_from_ytdlp(&url, parse_info_json(&sample).unwrap()).unwrap();
    assert_eq!(post.platform, PlatformId::Snapchat);
    assert_eq!(post.kind, ContentKind::Video);
    let primary = post.primary_video().unwrap();
    assert_eq!(primary.provenance, MediaSourceKind::External);
    assert_eq!(primary.duration_secs, Some(12));
    assert!(post.cover_url.is_some());

    let live: Value = serde_json::from_str(LIVE_FIXTURE).unwrap();
    assert!(matches!(
        build_post_from_ytdlp(&url, parse_info_json(&live).unwrap()),
        Err(Error::UnsupportedContent(_))
    ));
}
