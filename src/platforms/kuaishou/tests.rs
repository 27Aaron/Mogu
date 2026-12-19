use serde_json::Value;

use crate::{ContentKind, CredentialStatus, Error, PlatformId, VideoCodec};

use super::{
    KuaishouResolver, extract_share_url,
    parse::{parse_graphql_post, parse_html_post},
    share::extract_photo_id,
};

const GRAPHQL_VIDEO_FIXTURE: &str =
    include_str!("../../../tests/fixtures/kuaishou/graphql_video.json");
const APOLLO_VIDEO_FIXTURE: &str =
    include_str!("../../../tests/fixtures/kuaishou/apollo_state_video.html");
const INIT_ATLAS_FIXTURE: &str =
    include_str!("../../../tests/fixtures/kuaishou/init_state_atlas.html");
const MISSING_STATE_FIXTURE: &str =
    include_str!("../../../tests/fixtures/kuaishou/missing_state.html");

#[test]
fn extracts_kuaishou_short_web_and_fw_urls() {
    let short = extract_share_url("看看 https://v.kuaishou.com/abc123 這個影片").unwrap();
    assert_eq!(short.as_str(), "https://v.kuaishou.com/abc123");

    let web =
        extract_share_url("https://www.kuaishou.com/short-video/3xmp7ekxhsw3i9s?cc=share").unwrap();
    assert_eq!(extract_photo_id(&web).as_deref(), Some("3xmp7ekxhsw3i9s"));

    let fw = extract_share_url("https://v.m.chenzhongtech.com/fw/photo/3xphoto01").unwrap();
    assert_eq!(extract_photo_id(&fw).as_deref(), Some("3xphoto01"));

    assert!(matches!(
        extract_share_url("https://example.com/short-video/3xmp7ekxhsw3i9s"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_graphql_video_and_apollo_state_fixtures() {
    let gql: Value = serde_json::from_str(GRAPHQL_VIDEO_FIXTURE).unwrap();
    let video = parse_graphql_post("3xmp7ekxhsw3i9s", &gql).unwrap();
    assert_eq!(video.platform, PlatformId::Kuaishou);
    assert_eq!(video.kind, ContentKind::Video);
    let primary = video.primary_video().unwrap();
    assert_eq!(primary.duration_secs, Some(15));
    assert_eq!(primary.codec, VideoCodec::H265);
    assert_eq!(video.video_fallbacks().len(), 1);

    let apollo = parse_html_post("3xapollo01", APOLLO_VIDEO_FIXTURE).unwrap();
    assert_eq!(apollo.kind, ContentKind::Video);
    assert_eq!(apollo.title.as_deref(), Some("Apollo 影片頁"));
}

#[test]
fn parses_init_state_atlas_and_handles_missing_state() {
    let atlas = parse_html_post("3xatlas01", INIT_ATLAS_FIXTURE).unwrap();
    assert_eq!(atlas.kind, ContentKind::ImageSet);
    assert_eq!(atlas.media.len(), 2);

    assert!(matches!(
        parse_html_post("3xmissing", MISSING_STATE_FIXTURE),
        Err(Error::UpstreamChanged)
    ));
}

#[test]
fn maps_graphql_error_and_captcha_states() {
    let captcha = serde_json::json!({"errors": [{"message": "Need captcha"}]});
    assert!(matches!(
        parse_graphql_post("3x1", &captcha),
        Err(Error::RateLimited)
    ));

    let unauth = serde_json::json!({"data": null});
    assert!(matches!(
        parse_graphql_post("3x2", &unauth),
        Err(Error::LoginRequired)
    ));
}

#[test]
fn resolver_reports_credential_status_and_redacts_debug() {
    let resolver = KuaishouResolver::with_cookie("did=web_secret_did").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    let dbg = format!("{resolver:?}");
    assert!(!dbg.contains("web_secret_did"));
}
