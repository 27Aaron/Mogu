use serde_json::Value;

use crate::{ContentKind, CredentialStatus, Error, MediaItem, PlatformId};

use super::{
    DoubanResolver, extract_share_url,
    parse::{build_topic_post, parse_duration_secs},
};

const TOPIC_MIXED_FIXTURE: &str = include_str!("../../../tests/fixtures/douban/topic_mixed.json");
const TOPIC_TEXT_FIXTURE: &str = include_str!("../../../tests/fixtures/douban/topic_text.json");
const TOPIC_UNREVIEWED_FIXTURE: &str =
    include_str!("../../../tests/fixtures/douban/topic_unreviewed_media.json");

#[test]
fn extracts_douban_topic_mobile_and_short_links() {
    let topic = extract_share_url("https://www.douban.com/group/topic/508881448/?_i=abc").unwrap();
    assert_eq!(
        topic.as_str(),
        "https://www.douban.com/group/topic/508881448/"
    );

    let mobile = extract_share_url("https://m.douban.com/topic/508881448/").unwrap();
    assert_eq!(
        mobile.as_str(),
        "https://www.douban.com/group/topic/508881448/"
    );

    let short = extract_share_url("https://douc.cc/AbCdEf").unwrap();
    assert_eq!(short.host_str(), Some("douc.cc"));
}

#[test]
fn rejects_unsupported_douban_urls() {
    for raw in [
        "https://www.douban.com/gallery/topic/12345/",
        "https://www.douban.com/group/explore",
        "https://example.com/group/topic/12345/",
    ] {
        assert!(
            matches!(extract_share_url(raw), Err(Error::UnsupportedUrl)),
            "{raw}"
        );
    }
}

#[test]
fn parses_duration_strings_and_integers() {
    assert_eq!(
        parse_duration_secs(Some(&serde_json::json!("01:02:03"))),
        Some(3723)
    );
    assert_eq!(
        parse_duration_secs(Some(&serde_json::json!("02:30"))),
        Some(150)
    );
    assert_eq!(parse_duration_secs(Some(&serde_json::json!(42))), Some(42));
    assert_eq!(parse_duration_secs(Some(&serde_json::json!(0))), None);
    assert_eq!(parse_duration_secs(Some(&serde_json::json!(""))), None);
}

#[test]
fn parses_mixed_topic_fixture_into_video_image_and_animation() {
    let payload: Value = serde_json::from_str(TOPIC_MIXED_FIXTURE).unwrap();
    let post = build_topic_post("508881448", &payload).unwrap();
    assert_eq!(post.platform, PlatformId::Douban);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.media.len(), 3);
    assert!(matches!(post.media[0], MediaItem::Video { .. }));
    assert!(matches!(post.media[1], MediaItem::Image { .. }));
    assert!(matches!(post.media[2], MediaItem::Animation { .. }));
    assert_eq!(post.primary_video().unwrap().duration_secs, Some(42));
    assert!(post.content.as_deref().unwrap().contains("**影片**"));
}

#[test]
fn parses_pure_text_and_filters_unreviewed_hosts() {
    let text_payload: Value = serde_json::from_str(TOPIC_TEXT_FIXTURE).unwrap();
    let text_post = build_topic_post("508881449", &text_payload).unwrap();
    assert_eq!(text_post.kind, ContentKind::RichText);
    assert!(text_post.media.is_empty());
    assert!(text_post.content.as_deref().unwrap().contains("筆記段落"));

    let unreviewed: Value = serde_json::from_str(TOPIC_UNREVIEWED_FIXTURE).unwrap();
    let filtered = build_topic_post("508881450", &unreviewed).unwrap();
    assert_eq!(filtered.kind, ContentKind::RichText);
    assert!(filtered.media.is_empty());
}

#[test]
fn resolver_reports_credential_status_and_redacts_debug() {
    let resolver = DoubanResolver::with_cookie("dbcl2=\"123456:secret_token\"; bid=abc").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    let dbg = format!("{resolver:?}");
    assert!(!dbg.contains("secret_token"));
}

#[test]
fn parses_single_animation_topic() {
    let mut payload: Value = serde_json::from_str(TOPIC_MIXED_FIXTURE).unwrap();
    payload.as_object_mut().unwrap().remove("video_info");
    let photos = payload
        .get_mut("photos")
        .and_then(Value::as_array_mut)
        .unwrap();
    photos
        .retain(|photo| photo.pointer("/image/is_animated").and_then(Value::as_bool) == Some(true));
    assert_eq!(photos.len(), 1);

    let post = build_topic_post("508881451", &payload).unwrap();
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.media.len(), 1);
    assert!(matches!(post.media[0], MediaItem::Animation { .. }));
}
