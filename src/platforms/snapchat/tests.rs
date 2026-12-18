use url::Url;

use crate::{ContentKind, Error, MediaSourceKind, PlatformId, media::ytdlp::parse_info_json};

use super::{extract_share_url, parse::build_post_from_ytdlp};

#[test]
fn extracts_spotlight_and_user_urls() {
    let spotlight = extract_share_url(
        "https://www.snapchat.com/@creator.name/spotlight/W7_EDlXWTBiXAEEniNoMPwAAY",
    )
    .unwrap();
    assert_eq!(
        spotlight.as_str(),
        "https://www.snapchat.com/@creator.name/spotlight/W7_EDlXWTBiXAEEniNoMPwAAY"
    );

    let post = extract_share_url("https://snapchat.com/@creator/abc123?utm_source=share").unwrap();
    assert_eq!(post.as_str(), "https://snapchat.com/@creator/abc123");

    assert!(matches!(
        extract_share_url("https://www.snapchat.com/add/someone"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn maps_ytdlp_metadata_into_snapchat_post() {
    let url = Url::parse("https://www.snapchat.com/@creator/spotlight/abc123").unwrap();
    let sample = serde_json::json!({
        "id": "abc123",
        "title": "Snap Clip",
        "thumbnail": "https://cf-st.sc-cdn.net/d/thumb.jpg",
        "duration": 12,
        "width": 1080,
        "height": 1920
    });
    let post = build_post_from_ytdlp(&url, parse_info_json(&sample).unwrap()).unwrap();
    assert_eq!(post.platform, PlatformId::Snapchat);
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(
        post.primary_video().unwrap().provenance,
        MediaSourceKind::External
    );
}
