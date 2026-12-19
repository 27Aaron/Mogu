use serde_json::Value;

use crate::{ContentKind, CredentialStatus, Error, MediaItem, PlatformId};

use super::{
    InstagramResolver, extract_share_url,
    parse::{extract_embed_shortcode_media, parse_graph_node, parse_v1_post},
    share::{extract_shortcode, shortcode_to_media_id},
};

const V1_SIDECAR_FIXTURE: &str = include_str!("../../../tests/fixtures/instagram/v1_sidecar.json");
const GRAPH_VIDEO_FIXTURE: &str =
    include_str!("../../../tests/fixtures/instagram/graph_video.json");
const GRAPH_IMAGE_FIXTURE: &str =
    include_str!("../../../tests/fixtures/instagram/graph_image_only.json");
const EMBED_HTML_FIXTURE: &str =
    include_str!("../../../tests/fixtures/instagram/embed_captioned.html");

#[test]
fn extracts_instagram_post_reel_tv_and_share_urls() {
    let reel = extract_share_url("https://www.instagram.com/reel/C8abcDEF123/?igsh=xyz").unwrap();
    assert_eq!(reel.as_str(), "https://www.instagram.com/reel/C8abcDEF123/");
    assert_eq!(extract_shortcode(&reel).as_deref(), Some("C8abcDEF123"));

    let post = extract_share_url("https://instagram.com/p/C8postXYZ/?utm_source=ig").unwrap();
    assert_eq!(post.as_str(), "https://instagram.com/p/C8postXYZ/");

    let reels = extract_share_url("https://www.instagram.com/user.name/reels/C8reels01/").unwrap();
    assert_eq!(extract_shortcode(&reels).as_deref(), Some("C8reels01"));

    let share = extract_share_url("https://www.instagram.com/share/reel/AbCdEf/").unwrap();
    assert_eq!(share.path(), "/share/reel/AbCdEf/");

    assert!(matches!(
        extract_share_url("https://www.instagram.com/nasa/"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn decodes_shortcodes_and_rejects_invalid_characters() {
    assert_eq!(shortcode_to_media_id("B").unwrap(), 1);
    assert_eq!(shortcode_to_media_id("BA").unwrap(), 64);
    assert!(matches!(
        shortcode_to_media_id("bad!char"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_v1_sidecar_fixture_with_video_fallbacks() {
    let payload: Value = serde_json::from_str(V1_SIDECAR_FIXTURE).unwrap();
    let post = parse_v1_post("C8sidecar01", &payload).unwrap();
    assert_eq!(post.platform, PlatformId::Instagram);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.media.len(), 2);
    assert!(matches!(post.media[0], MediaItem::Image { .. }));
    assert!(matches!(post.media[1], MediaItem::Video { .. }));
    assert_eq!(post.title.as_deref(), Some("Carousel post caption"));
    if let MediaItem::Video { primary, fallbacks } = &post.media[1] {
        assert_eq!(primary.duration_secs, Some(15));
        assert_eq!(fallbacks.len(), 1);
    }
}

#[test]
fn parses_graphql_video_image_and_embed_html_fixtures() {
    let vid_val: Value = serde_json::from_str(GRAPH_VIDEO_FIXTURE).unwrap();
    let vid = parse_graph_node("C8video001", &vid_val).unwrap();
    assert_eq!(vid.kind, ContentKind::Video);
    assert_eq!(vid.primary_video().unwrap().duration_secs, Some(22));

    let img_val: Value = serde_json::from_str(GRAPH_IMAGE_FIXTURE).unwrap();
    let img = parse_graph_node("C8image001", &img_val).unwrap();
    assert_eq!(img.kind, ContentKind::ImageSet);
    assert_eq!(img.media.len(), 1);

    let embed_node = extract_embed_shortcode_media(EMBED_HTML_FIXTURE).expect("embed node");
    let embed_post = parse_graph_node("C8embed01", &embed_node).unwrap();
    assert_eq!(embed_post.kind, ContentKind::ImageSet);
    assert_eq!(embed_post.media.len(), 2);
}

#[test]
fn resolver_reports_credential_status_and_redacts_debug() {
    let resolver = InstagramResolver::with_cookie("sessionid=secret; csrftoken=tok").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    let dbg = format!("{resolver:?}");
    assert!(!dbg.contains("secret"));
    assert!(dbg.contains("has_cookie: true"));
}
