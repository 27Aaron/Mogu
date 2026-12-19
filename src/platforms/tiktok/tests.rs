use serde_json::Value;
use url::Url;

use crate::{
    ContentKind, CredentialStatus, Error, MediaSourceKind, PlatformId,
    media::ytdlp::parse_info_json,
};

use super::{
    TikTokResolver, extract_share_url,
    parse::{build_post_from_universal, build_post_from_ytdlp, extract_universal_data},
    share::extract_item_id,
};

const REHYDRATION_VIDEO_FIXTURE: &str =
    include_str!("../../../tests/fixtures/tiktok/rehydration_video.html");
const SLIDESHOW_FIXTURE: &str =
    include_str!("../../../tests/fixtures/tiktok/rehydration_slideshow.json");
const DELETED_FIXTURE: &str =
    include_str!("../../../tests/fixtures/tiktok/rehydration_deleted.json");
const YTDLP_VIDEO_FIXTURE: &str = include_str!("../../../tests/fixtures/tiktok/ytdlp_video.json");

#[test]
fn extracts_tiktok_video_photo_mobile_and_short_urls() {
    let video = extract_share_url(
        "https://www.tiktok.com/@tiktok/video/7106594312292453675?is_from_webapp=1",
    )
    .unwrap();
    assert_eq!(
        extract_item_id(&video).as_deref(),
        Some("7106594312292453675")
    );

    let photo =
        extract_share_url("https://www.tiktok.com/@user/photo/7312345678901234568").unwrap();
    assert_eq!(
        extract_item_id(&photo).as_deref(),
        Some("7312345678901234568")
    );

    let mobile_v = extract_share_url("https://m.tiktok.com/v/7312345678901234569.html").unwrap();
    assert_eq!(
        extract_item_id(&mobile_v).as_deref(),
        Some("7312345678901234569")
    );

    let short = extract_share_url("https://vt.tiktok.com/ZSNabcdef/").unwrap();
    assert_eq!(short.host_str(), Some("vt.tiktok.com"));

    assert!(matches!(
        extract_share_url("https://www.tiktok.com/share/user/123"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_universal_video_preferring_highest_bitrate_and_slideshow() {
    let scope = extract_universal_data(REHYDRATION_VIDEO_FIXTURE).unwrap();
    let post = build_post_from_universal("7106594312292453675", &scope).unwrap();
    assert_eq!(post.platform, PlatformId::Tiktok);
    assert_eq!(post.kind, ContentKind::Video);
    let primary = post.primary_video().unwrap();
    assert_eq!(primary.width, Some(1080));
    assert_eq!(primary.duration_secs, Some(18));
    assert_eq!(post.video_fallbacks().len(), 1);

    let slideshow: Value = serde_json::from_str(SLIDESHOW_FIXTURE).unwrap();
    let photo_post = build_post_from_universal("7312345678901234568", &slideshow).unwrap();
    assert_eq!(photo_post.kind, ContentKind::ImageSet);
    assert_eq!(photo_post.media.len(), 2);
}

#[test]
fn maps_deleted_and_ytdlp_fallback_fixtures() {
    let deleted: Value = serde_json::from_str(DELETED_FIXTURE).unwrap();
    assert!(matches!(
        build_post_from_universal("7106594312292453675", &deleted),
        Err(Error::NotFound)
    ));

    let url = Url::parse("https://www.tiktok.com/@tiktok/video/7106594312292453675").unwrap();
    let ytdlp_val: Value = serde_json::from_str(YTDLP_VIDEO_FIXTURE).unwrap();
    let fallback = build_post_from_ytdlp(&url, parse_info_json(&ytdlp_val).unwrap()).unwrap();
    assert_eq!(
        fallback.primary_video().unwrap().provenance,
        MediaSourceKind::External
    );
    assert_eq!(fallback.primary_video().unwrap().duration_secs, Some(25));
}

#[test]
fn resolver_reports_credential_status_and_redacts_debug() {
    let resolver = TikTokResolver::with_cookie("sessionid=tiktok_secret").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    let dbg = format!("{resolver:?}");
    assert!(!dbg.contains("tiktok_secret"));
}
