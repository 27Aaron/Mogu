use url::Url;

use crate::{ContentKind, CredentialStatus, MediaItem, PlatformId};

use super::{TwitterResolver, extract_share_url, parse::parse_tweet_graphql};

#[test]
fn normalizes_twitter_and_mirror_hosts_to_x_com() {
    let url =
        extract_share_url("https://fixupx.com/rustlang/status/1800000000000000001?s=20").unwrap();
    assert_eq!(
        url.as_str(),
        "https://x.com/rustlang/status/1800000000000000001"
    );

    let article = extract_share_url("https://twitter.com/i/article/1900000000000000002").unwrap();
    assert_eq!(
        article.as_str(),
        "https://x.com/i/article/1900000000000000002"
    );
}

#[test]
fn parses_tweet_mixed_media_and_x_article_markdown() {
    let url = Url::parse("https://x.com/rustlang/status/1800000000000000001").unwrap();
    let tweet_payload = serde_json::json!({
        "data": {
            "tweetResult": {
                "result": {
                    "rest_id": "1800000000000000001",
                    "legacy": {
                        "full_text": "Check https://t.co/link1 https://t.co/pic1",
                        "entities": {
                            "urls": [{"url": "https://t.co/link1", "expanded_url": "https://rust-lang.org"}],
                            "media": [{"url": "https://t.co/pic1"}]
                        },
                        "extended_entities": {
                            "media": [
                                {
                                    "type": "photo",
                                    "url": "https://t.co/pic1",
                                    "media_url_https": "https://pbs.twimg.com/media/abc.jpg",
                                    "original_info": {"width": 1200, "height": 800}
                                },
                                {
                                    "type": "animated_gif",
                                    "url": "https://t.co/pic1",
                                    "media_url_https": "https://pbs.twimg.com/tweet_video_thumb/g.jpg",
                                    "original_info": {"width": 480, "height": 480},
                                    "video_info": {
                                        "variants": [{"content_type": "video/mp4", "bit_rate": 0, "url": "https://video.twimg.com/tweet_video/g.mp4"}]
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        }
    });
    let post = parse_tweet_graphql(&url, "1800000000000000001", &tweet_payload).unwrap();
    assert_eq!(post.platform, PlatformId::Twitter);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.content.as_deref(), Some("Check https://rust-lang.org"));
    assert!(matches!(post.media[0], MediaItem::Image { .. }));
    assert!(matches!(post.media[1], MediaItem::Animation { .. }));

    let article_payload = serde_json::json!({
        "data": {
            "tweetResult": {
                "result": {
                    "rest_id": "1900000000000000002",
                    "legacy": {"full_text": ""},
                    "article": {
                        "article_results": {
                            "result": {
                                "title": "My X Article",
                                "cover_media": {"media_info": {"original_img_url": "https://pbs.twimg.com/media/cover.jpg"}},
                                "content_state": {
                                    "blocks": [
                                        {"type": "header-one", "text": "Intro", "inlineStyleRanges": [], "entityRanges": []},
                                        {"type": "unstyled", "text": "Hello Rust", "inlineStyleRanges": [{"style": "Bold", "offset": 6, "length": 4}], "entityRanges": []}
                                    ],
                                    "entityMap": []
                                }
                            }
                        }
                    }
                }
            }
        }
    });
    let article_post = parse_tweet_graphql(&url, "1900000000000000002", &article_payload).unwrap();
    assert_eq!(article_post.title.as_deref(), Some("My X Article"));
    assert!(article_post.content.as_deref().unwrap().contains("# Intro"));
    assert!(
        article_post
            .content
            .as_deref()
            .unwrap()
            .contains("Hello **Rust**")
    );

    let resolver = TwitterResolver::with_cookie("ct0=abc; auth_token=def").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
}
