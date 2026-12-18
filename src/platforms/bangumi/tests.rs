use crate::{ContentKind, Error, PlatformId};

use super::{
    extract_share_url,
    parse::{build_blog_post, build_topic_post, convert_bbcode},
    share::{BangumiKind, BangumiTarget},
};

#[test]
fn extracts_subject_group_rakuen_and_blog_urls() {
    let subject = extract_share_url("https://bgm.tv/subject/topic/12345").unwrap();
    assert_eq!(subject.as_str(), "https://bgm.tv/subject/topic/12345");

    let rakuen = extract_share_url("https://chii.in/rakuen/topic/group/67890").unwrap();
    assert_eq!(rakuen.as_str(), "https://bgm.tv/group/topic/67890");

    let blog = extract_share_url("https://bangumi.tv/blog/55555").unwrap();
    assert_eq!(blog.as_str(), "https://bgm.tv/blog/55555");

    assert!(matches!(
        extract_share_url("https://bgm.tv/subject/12345"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn converts_bbcode_and_builds_blog_and_topic_posts() {
    let (md, imgs) = convert_bbcode(
        "[b]粗體[/b] [i]斜體[/i] [url=https://bgm.tv]連結[/url]\n[photo]ab/cd/1.jpg[/photo]\n[quote]引用[/quote]",
    );
    assert!(md.contains("**粗體** *斜體* [連結](https://bgm.tv)"));
    assert!(md.contains("![](https://lain.bgm.tv/pic/photo/l/ab/cd/1.jpg)"));
    assert!(md.contains("> 引用"));
    assert_eq!(imgs, vec!["https://lain.bgm.tv/pic/photo/l/ab/cd/1.jpg"]);

    let target = BangumiTarget {
        kind: BangumiKind::Blog,
        id: "55555".into(),
    };
    let blog = serde_json::json!({
        "title": "日誌標題",
        "content": "正文 [photo]aa/bb.jpg[/photo]"
    });
    let photos = serde_json::json!({
        "data": [{"target": "aa/bb.jpg"}, {"target": "cc/dd.jpg"}]
    });
    let post = build_blog_post(&target, &blog, Some(&photos)).unwrap();
    assert_eq!(post.platform, PlatformId::Bangumi);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.media.len(), 2);

    let text_topic = serde_json::json!({
        "title": "純文字討論",
        "replies": [{"content": "只有文字沒有圖片"}]
    });
    let topic_target = BangumiTarget {
        kind: BangumiKind::GroupTopic,
        id: "99".into(),
    };
    let text_post = build_topic_post(&topic_target, &text_topic).unwrap();
    assert_eq!(text_post.kind, ContentKind::RichText);
    assert!(text_post.media.is_empty());
}
