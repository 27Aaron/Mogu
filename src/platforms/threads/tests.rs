use url::Url;

use crate::{ContentKind, MediaItem, PlatformId};

use super::{
    extract_share_url,
    parse::parse_graphql_post,
    share::{extract_shortcode, shortcode_to_pk},
};

#[test]
fn extracts_threads_urls_and_decodes_shortcode_to_pk() {
    let post = extract_share_url("https://www.threads.net/@zuck/post/C8abc123_-?xmt=1").unwrap();
    assert_eq!(
        post.as_str(),
        "https://www.threads.com/@zuck/post/C8abc123_-"
    );
    assert_eq!(extract_shortcode(&post).as_deref(), Some("C8abc123_-"));

    assert_eq!(shortcode_to_pk("B").unwrap(), 1);
    assert_eq!(shortcode_to_pk("BA").unwrap(), 64);
}

#[test]
fn parses_carousel_and_text_only_threads_posts() {
    let url = Url::parse("https://www.threads.com/@zuck/post/C8abc").unwrap();
    let payload = serde_json::json!({
        "data": {
            "data": {
                "edges": [{
                    "node": {
                        "thread_items": [{
                            "post": {
                                "code": "C8abc",
                                "caption": { "text": "Threads carousel caption" },
                                "media_type": 8,
                                "carousel_media": [
                                    {
                                        "image_versions2": {
                                            "candidates": [{"url": "https://scontent.cdninstagram.com/v/img1.jpg", "width": 1080, "height": 1080}]
                                        }
                                    },
                                    {
                                        "original_width": 720,
                                        "original_height": 1280,
                                        "image_versions2": {
                                            "candidates": [{"url": "https://scontent.cdninstagram.com/v/thumb.jpg"}]
                                        },
                                        "video_versions": [{"url": "https://video.fbcdn.net/v/clip.mp4"}]
                                    }
                                ]
                            }
                        }]
                    }
                }]
            }
        }
    });
    let post = parse_graphql_post(&url, "C8abc", &payload).unwrap();
    assert_eq!(post.platform, PlatformId::Threads);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.media.len(), 2);
    assert!(matches!(post.media[0], MediaItem::Image { .. }));
    assert!(matches!(post.media[1], MediaItem::Video { .. }));

    let text_payload = serde_json::json!({
        "data": {
            "data": {
                "edges": [{
                    "node": {
                        "thread_items": [{
                            "post": {
                                "code": "C8txt",
                                "caption": { "text": "Pure text thread" },
                                "media_type": 19
                            }
                        }]
                    }
                }]
            }
        }
    });
    let text_post = parse_graphql_post(&url, "C8txt", &text_payload).unwrap();
    assert_eq!(text_post.kind, ContentKind::Text);
    assert_eq!(text_post.content.as_deref(), Some("Pure text thread"));
}
