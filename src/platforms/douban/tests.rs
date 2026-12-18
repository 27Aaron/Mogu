use crate::{ContentKind, Error, MediaItem, PlatformId};

use super::{
    extract_share_url,
    parse::{build_topic_post, parse_duration_secs},
};

#[test]
fn extracts_douban_topic_and_short_links() {
    let topic = extract_share_url("https://www.douban.com/group/topic/301234567/?_i=abc").unwrap();
    assert_eq!(
        topic.as_str(),
        "https://www.douban.com/group/topic/301234567/"
    );

    let mobile = extract_share_url("https://m.douban.com/topic/301234567/").unwrap();
    assert_eq!(
        mobile.as_str(),
        "https://www.douban.com/group/topic/301234567/"
    );

    let short = extract_share_url("https://douc.cc/AbCdEf").unwrap();
    assert_eq!(short.host_str(), Some("douc.cc"));

    assert!(matches!(
        extract_share_url("https://www.douban.com/gallery/topic/12345/"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_mixed_topic_animations_duration_and_pure_text() {
    assert_eq!(
        parse_duration_secs(Some(&serde_json::json!("01:02:03"))),
        Some(3723)
    );
    assert_eq!(
        parse_duration_secs(Some(&serde_json::json!("02:30"))),
        Some(150)
    );

    let payload = serde_json::json!({
        "title": "小組測試話題",
        "content": "<p>正文段落</p>",
        "photos": [
            {
                "image": {
                    "is_animated": false,
                    "large": {"url": "https://img1.doubanio.com/view/group_topic/l/public/p1.jpg", "width": 1000, "height": 800}
                }
            },
            {
                "image": {
                    "is_animated": true,
                    "normal": {"url": "https://img1.doubanio.com/view/group_topic/m/public/p2.jpg"},
                    "video": {"url": "https://img1.doubanio.com/view/group_topic/raw/public/p2.mp4", "width": 480, "height": 360}
                }
            }
        ]
    });
    let post = build_topic_post("301234567", &payload).unwrap();
    assert_eq!(post.platform, PlatformId::Douban);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.media.len(), 2);
    assert!(matches!(post.media[0], MediaItem::Image { .. }));
    assert!(matches!(post.media[1], MediaItem::Animation { .. }));
    assert_eq!(post.content.as_deref(), Some("正文段落"));

    let text_only = serde_json::json!({
        "title": "純文字話題",
        "content": "<p>沒有圖片的正文</p>",
        "photos": []
    });
    let text_post = build_topic_post("301234568", &text_only).unwrap();
    assert_eq!(text_post.kind, ContentKind::RichText);
    assert!(text_post.media.is_empty());
}
