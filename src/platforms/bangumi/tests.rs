use serde_json::Value;

use crate::{ContentKind, Error, PlatformId};

use super::{
    extract_share_url,
    parse::{build_blog_post, build_topic_post, convert_bbcode},
    share::{BangumiKind, BangumiTarget},
};

const BLOG_FIXTURE: &str = include_str!("../../../tests/fixtures/bangumi/blog.json");
const BLOG_PHOTOS_FIXTURE: &str = include_str!("../../../tests/fixtures/bangumi/blog_photos.json");
const TOPIC_TEXT_FIXTURE: &str = include_str!("../../../tests/fixtures/bangumi/topic_text.json");
const TOPIC_EMPTY_FIXTURE: &str = include_str!("../../../tests/fixtures/bangumi/topic_empty.json");

#[test]
fn extracts_subject_group_rakuen_and_blog_urls() {
    let subject = extract_share_url("https://bgm.tv/subject/topic/12345").unwrap();
    assert_eq!(subject.as_str(), "https://bgm.tv/subject/topic/12345");

    let group = extract_share_url("https://bgm.tv/group/topic/478624?from=share#post_1").unwrap();
    assert_eq!(group.as_str(), "https://bgm.tv/group/topic/478624");

    let rakuen = extract_share_url("https://chii.in/rakuen/topic/group/67890").unwrap();
    assert_eq!(rakuen.as_str(), "https://bgm.tv/group/topic/67890");

    let blog = extract_share_url("https://bangumi.tv/blog/55555").unwrap();
    assert_eq!(blog.as_str(), "https://bgm.tv/blog/55555");
}

#[test]
fn rejects_non_topic_and_untrusted_bangumi_urls() {
    for raw in [
        "https://bgm.tv/subject/12345",
        "https://bgm.tv/user/someone",
        "https://example.com/group/topic/12345",
    ] {
        assert!(
            matches!(extract_share_url(raw), Err(Error::UnsupportedUrl)),
            "{raw}"
        );
    }
}

#[test]
fn converts_bbcode_tags_to_markdown_and_extracts_images() {
    let (md, imgs) = convert_bbcode(
        "[b]粗體[/b] [i]斜體[/i] [s]刪除[/s] [url=https://bgm.tv]連結[/url]\n[photo]ab/cd/1.jpg[/photo]\n[img]https://lain.bgm.tv/pic/a.jpg[/img]\n[quote]引用[/quote]\n[code]x = 1[/code]\n[user]alice[/user]",
    );
    assert!(md.contains("**粗體** *斜體* ~~刪除~~ [連結](https://bgm.tv)"));
    assert!(md.contains("![](https://lain.bgm.tv/pic/photo/l/ab/cd/1.jpg)"));
    assert!(md.contains("![](https://lain.bgm.tv/pic/a.jpg)"));
    assert!(md.contains("> 引用"));
    assert!(md.contains("```\nx = 1\n```"));
    assert!(md.contains("@alice"));
    assert_eq!(
        imgs,
        vec![
            "https://lain.bgm.tv/pic/photo/l/ab/cd/1.jpg",
            "https://lain.bgm.tv/pic/a.jpg",
        ]
    );
}

#[test]
fn parses_blog_fixture_with_deduplicated_photos() {
    let blog: Value = serde_json::from_str(BLOG_FIXTURE).unwrap();
    let photos: Value = serde_json::from_str(BLOG_PHOTOS_FIXTURE).unwrap();
    let target = BangumiTarget {
        kind: BangumiKind::Blog,
        id: "55555".into(),
    };
    let post = build_blog_post(&target, &blog, Some(&photos)).unwrap();
    assert_eq!(post.platform, PlatformId::Bangumi);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.media.len(), 2);
    assert_eq!(post.title.as_deref(), Some("Bangumi 日誌測試"));
    let md = post.content.as_deref().unwrap();
    assert!(md.contains("![](https://lain.bgm.tv/pic/photo/l/ef/gh/attached2.jpg)"));
}

#[test]
fn parses_text_only_and_rejects_empty_topic_fixtures() {
    let topic: Value = serde_json::from_str(TOPIC_TEXT_FIXTURE).unwrap();
    let target = BangumiTarget {
        kind: BangumiKind::GroupTopic,
        id: "478624".into(),
    };
    let post = build_topic_post(&target, &topic).unwrap();
    assert_eq!(post.kind, ContentKind::RichText);
    assert!(post.media.is_empty());
    assert!(post.content.as_deref().unwrap().contains("~~刪除線~~"));

    let empty: Value = serde_json::from_str(TOPIC_EMPTY_FIXTURE).unwrap();
    assert!(matches!(
        build_topic_post(&target, &empty),
        Err(Error::MediaUnavailable)
    ));
}

#[test]
fn deeply_nested_bbcode_does_not_overflow_the_stack() {
    let deep = format!("{}hi{}", "[b]".repeat(5_000), "[/b]".repeat(5_000));
    let (md, _) = convert_bbcode(&deep);
    assert!(md.contains("hi"));
}
