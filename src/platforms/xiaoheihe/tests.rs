use crate::{ContentKind, MediaItem, PlatformId};

use super::{
    extract_share_url,
    parse::{original_image_url, parse_link_tree},
    share::extract_link_id,
    sign::compute_hkey,
};

#[test]
fn hkey_matches_golden_vector_bit_for_bit() {
    let hkey = compute_hkey(
        "/bbs/app/link/tree",
        1_700_000_001,
        "0123456789ABCDEF0123456789ABCDEF",
    );
    assert_eq!(hkey, "YT27P47");
}

#[test]
fn extracts_xiaoheihe_urls_and_recovers_original_images() {
    let url =
        extract_share_url("https://api.xiaoheihe.cn/v3/bbs/app/api/web/share?link_id=123456789")
            .unwrap();
    assert_eq!(extract_link_id(&url).as_deref(), Some("123456789"));

    let direct = extract_share_url("https://www.xiaoheihe.cn/app/bbs/link/987654321").unwrap();
    assert_eq!(extract_link_id(&direct).as_deref(), Some("987654321"));

    assert_eq!(
        original_image_url("https://imgheybox.max-c.com/bbs/2026/a/thumb.jpg?x-oss=1"),
        "https://imgheybox.max-c.com/bbs/2026/a.jpg"
    );
}

#[test]
fn parses_video_and_mixed_image_gif_posts() {
    let video_res = serde_json::json!({
        "link": {
            "title": "小黑盒影片",
            "text": "影片說明",
            "has_video": true,
            "video_url": "https://cdn.max-c.com/v/clip.mp4",
            "video_thumb": "https://imgheybox.max-c.com/v/thumb.jpg"
        }
    });
    let video = parse_link_tree("100", &video_res).unwrap();
    assert_eq!(video.platform, PlatformId::Xiaoheihe);
    assert_eq!(video.kind, ContentKind::Video);

    let blocks = serde_json::json!([
        {"type": "html", "text": "<p>正文介紹</p>"},
        {"type": "img", "url": "https://imgheybox.max-c.com/p/1/thumb.jpg?q=80", "width": 1000, "height": 800},
        {"type": "img", "url": "https://imgheybox.max-c.com/p/2.gif", "width": 400, "height": 400}
    ]);
    let mixed_res = serde_json::json!({
        "link": {
            "title": "圖文混排",
            "text": blocks.to_string(),
            "has_video": false
        }
    });
    let mixed = parse_link_tree("101", &mixed_res).unwrap();
    assert_eq!(mixed.kind, ContentKind::Mixed);
    assert!(matches!(mixed.media[0], MediaItem::Image { .. }));
    assert!(matches!(mixed.media[1], MediaItem::Animation { .. }));
    assert_eq!(
        mixed.media_sources().next().unwrap().url.as_str(),
        "https://imgheybox.max-c.com/p/1.jpg"
    );
}
