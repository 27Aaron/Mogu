use reqwest::StatusCode;
use url::Url;

use super::{
    parse::build_post,
    resolver::map_status,
    share::{extract_share_url, normalize_share_url},
};
use crate::{
    Error, PlatformId, Result,
    model::{ContentKind, ResolvedPost},
};

const POST_FIXTURE: &str = include_str!("../../../tests/fixtures/jandan/post.html");
const NO_HEADING_FIXTURE: &str = include_str!("../../../tests/fixtures/jandan/no_heading.html");
const NUMBER_HEADING_FIXTURE: &str =
    include_str!("../../../tests/fixtures/jandan/number_heading.html");
const TEXT_ONLY_FIXTURE: &str = include_str!("../../../tests/fixtures/jandan/text_only.html");
const MISSING_CONTAINER_FIXTURE: &str =
    include_str!("../../../tests/fixtures/jandan/missing_container.html");

const POST_URL: &str = "https://jandan.net/p/124561";
const TOPIC_URL: &str = "https://jandan.net/t/123456";

fn build(fixture: &str, raw: &str, post_id: &str) -> Result<ResolvedPost> {
    build_post(
        fixture,
        Url::parse(raw).expect("test URL must parse"),
        post_id.to_owned(),
    )
}

#[test]
fn extracts_both_post_sections_from_share_text() {
    let post = extract_share_url("看看這個 https://jandan.net/p/124561。 謝謝").expect("post URL");
    assert_eq!(post.as_str(), POST_URL);

    let topic = extract_share_url("https://jandan.net/t/123456").expect("topic URL");
    assert_eq!(topic.as_str(), TOPIC_URL);
}

#[test]
fn normalizes_www_http_query_and_fragments() {
    for raw in [
        "https://www.jandan.net/p/124561",
        "http://jandan.net/p/124561",
        "https://jandan.net/p/124561?utm_source=copy#comment",
        "jandan.net/p/124561",
    ] {
        assert_eq!(
            extract_share_url(raw).expect(raw).as_str(),
            POST_URL,
            "{raw}"
        );
    }
}

#[test]
fn derives_numeric_post_id_and_rejects_unsafe_or_malformed_urls() {
    let normalized =
        normalize_share_url(&Url::parse("https://www.jandan.net/p/000124561").unwrap()).unwrap();
    assert_eq!(normalized.post_id, "124561");
    assert_eq!(normalized.canonical_url.as_str(), POST_URL);

    for raw in [
        "https://jandan.net/p/abc",
        "https://jandan.net/p/",
        "https://jandan.net/x/124561",
        "https://jandan.net/p/124561/extra",
        "https://jandan.net.evil.test/p/124561",
        "https://jandan.net./p/124561",
        "https://user@jandan.net/p/124561",
        "https://jandan.net:8443/p/124561",
        "ftp://jandan.net/p/124561",
        "https://jandan.net/p/123456789012345678901",
    ] {
        let url = Url::parse(raw).expect("test URL must parse");
        assert!(
            normalize_share_url(&url).is_err(),
            "expected rejection for {raw}"
        );
    }
    assert!(matches!(
        extract_share_url("https://www.example.com/p/124561"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_ordered_deduplicated_images_and_content() {
    let post = build(POST_FIXTURE, POST_URL, "124561").expect("post fixture");
    assert_eq!(post.platform, PlatformId::Jandan);
    // Fixture includes `three.gif`, classified as Animation -> Mixed.
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.title.as_deref(), Some("示例煎蛋文章"));

    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://img.wangmoyu.com/mw1024/one.jpg",
            "https://img.jandan.net/legacy/two.png",
            "https://jandan.net/static/three.gif",
        ]
    );
    assert_eq!(post.cover_url.as_ref().map(Url::as_str), Some(urls[0]));

    let content = post.content.as_deref().expect("post Markdown content");
    assert!(content.contains("第一段正文內容。"), "content: {content}");
    assert!(content.contains("## 小標題"), "content: {content}");
    assert!(
        content.contains("![Image](https://img.wangmoyu.com/mw1024/one.jpg)"),
        "content: {content}"
    );
    assert!(
        !content.contains("ignored.example")
            && !content.contains("placeholder")
            && !content.contains("unreviewed.example.com")
            && !content.contains("data:image"),
        "unreviewed or placeholder images leaked into the content"
    );
}

#[test]
fn falls_back_to_the_first_line_when_the_heading_is_absent() {
    let post = build(NO_HEADING_FIXTURE, POST_URL, "124561").expect("no heading fixture");
    assert_eq!(post.title.as_deref(), Some("第一行標題"));
}

#[test]
fn replaces_a_post_number_heading_with_the_first_line() {
    let post = build(NUMBER_HEADING_FIXTURE, POST_URL, "124561").expect("number heading fixture");
    assert_eq!(post.title.as_deref(), Some("真正的標題"));
}

#[test]
fn parses_text_only_posts_as_rich_text() {
    let post = build(TEXT_ONLY_FIXTURE, POST_URL, "124561").expect("text-only post should resolve");
    assert_eq!(post.kind, ContentKind::RichText);
    assert!(post.media.is_empty());
    assert_eq!(post.title.as_deref(), Some("只有文字"));
    assert!(post.content.as_deref().unwrap().contains("沒有任何圖片"));
}

#[test]
fn returns_upstream_changed_when_the_content_container_is_missing() {
    let error = build(MISSING_CONTAINER_FIXTURE, POST_URL, "124561")
        .expect_err("missing container should be an upstream change");
    assert!(matches!(error, Error::UpstreamChanged));
}

#[test]
fn maps_upstream_statuses() {
    assert!(map_status(StatusCode::OK).is_ok());
    assert!(matches!(
        map_status(StatusCode::NOT_FOUND),
        Err(Error::NotFound)
    ));
    assert!(matches!(map_status(StatusCode::GONE), Err(Error::NotFound)));
    assert!(matches!(
        map_status(StatusCode::FORBIDDEN),
        Err(Error::RateLimited)
    ));
    assert!(matches!(
        map_status(StatusCode::TOO_MANY_REQUESTS),
        Err(Error::RateLimited)
    ));
    assert!(matches!(
        map_status(StatusCode::INTERNAL_SERVER_ERROR),
        Err(Error::Network(_))
    ));
}
