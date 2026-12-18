use crate::{ContentKind, CredentialStatus, MediaItem, PlatformId};

use super::{
    InstagramResolver, extract_share_url,
    parse::{parse_graph_node, parse_v1_post},
    share::{extract_shortcode, shortcode_to_media_id},
};

#[test]
fn extracts_instagram_urls_and_decodes_shortcodes() {
    let reel = extract_share_url("https://www.instagram.com/reel/C8abcDEF123/?igsh=xyz").unwrap();
    assert_eq!(reel.as_str(), "https://www.instagram.com/reel/C8abcDEF123/");
    assert_eq!(extract_shortcode(&reel).as_deref(), Some("C8abcDEF123"));
    assert_eq!(shortcode_to_media_id("B").unwrap(), 1);
}

#[test]
fn parses_v1_sidecar_and_graph_video_posts() {
    let v1_sidecar = serde_json::json!({
        "code": "C8sidecar",
        "media_type": 8,
        "caption": {"text": "Carousel post"},
        "carousel_media": [
            {
                "original_width": 1080,
                "original_height": 1350,
                "image_versions2": {"candidates": [{"url": "https://scontent.cdninstagram.com/v/p1.jpg"}]}
            },
            {
                "original_width": 720,
                "original_height": 1280,
                "video_duration": 14.6,
                "image_versions2": {"candidates": [{"url": "https://scontent.cdninstagram.com/v/thumb.jpg"}]},
                "video_versions": [{"url": "https://video.fbcdn.net/v/clip.mp4"}]
            }
        ]
    });
    let post = parse_v1_post("C8sidecar", &v1_sidecar).unwrap();
    assert_eq!(post.platform, PlatformId::Instagram);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.media.len(), 2);
    assert!(matches!(post.media[0], MediaItem::Image { .. }));
    assert!(matches!(post.media[1], MediaItem::Video { .. }));

    let graph_video = serde_json::json!({
        "__typename": "GraphVideo",
        "shortcode": "C8vid",
        "display_url": "https://scontent.cdninstagram.com/v/poster.jpg",
        "video_url": "https://video.cdninstagram.com/v/reel.mp4",
        "video_duration": 22.0,
        "dimensions": {"width": 1080, "height": 1920}
    });
    let vid = parse_graph_node("C8vid", &graph_video).unwrap();
    assert_eq!(vid.kind, ContentKind::Video);
    assert_eq!(vid.primary_video().unwrap().duration_secs, Some(22));

    let resolver = InstagramResolver::with_cookie("sessionid=secret; csrftoken=tok").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    assert!(!format!("{resolver:?}").contains("secret"));
}
