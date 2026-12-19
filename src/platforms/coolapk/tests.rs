use reqwest::StatusCode;
use url::Url;

use super::{
    parse::{build_post, original_media_path},
    resolver::map_status,
    share::{extract_request_url, extract_share_url, normalize_share_url},
};
use crate::{
    Error, PlatformId, Result,
    model::{ContentKind, ResolvedPost},
};

const ARTICLE_FIXTURE: &str = include_str!("../../../tests/fixtures/coolapk/article.html");
const SHORT_FIXTURE: &str = include_str!("../../../tests/fixtures/coolapk/short.html");
const TEXT_ONLY_FIXTURE: &str = include_str!("../../../tests/fixtures/coolapk/text_only.html");
const MISSING_CONTAINER_FIXTURE: &str =
    include_str!("../../../tests/fixtures/coolapk/missing_container.html");

const FEED_URL: &str = "https://www.coolapk.com/feed/70163953";
const PICTURE_URL: &str = "https://www.coolapk.com/picture/123456";

fn build(fixture: &str, raw: &str, post_id: &str, has_access_params: bool) -> Result<ResolvedPost> {
    build_post(
        fixture,
        Url::parse(raw).expect("test URL must parse"),
        post_id.to_owned(),
        has_access_params,
    )
}

#[test]
fn extracts_feed_and_picture_urls_from_share_text() {
    let feed = extract_share_url("看看这个 https://www.coolapk.com/feed/70163953。 谢谢")
        .expect("feed URL");
    assert_eq!(feed.as_str(), FEED_URL);

    let picture = extract_share_url("https://www.coolapk.com/picture/123456").expect("picture URL");
    assert_eq!(picture.as_str(), PICTURE_URL);
}

#[test]
fn upgrades_http_and_preserves_only_access_parameters_for_the_request() {
    let feed = extract_request_url(
        "http://www.coolapk.com/feed/70163953?shareKey=abc&utm_source=copy&shareFrom=web",
    )
    .expect("http feed URL is upgraded");
    assert_eq!(
        feed.as_str(),
        "https://www.coolapk.com/feed/70163953?shareKey=abc"
    );

    let picture = extract_request_url("https://www.coolapk.com/picture/123456?s=xyz&spm=1#detail")
        .expect("picture URL");
    assert_eq!(
        picture.as_str(),
        "https://www.coolapk.com/picture/123456?s=xyz"
    );

    let canonical =
        extract_share_url("https://www.coolapk.com/feed/70163953?shareKey=abc&utm_source=copy")
            .expect("canonical feed URL");
    assert_eq!(canonical.as_str(), FEED_URL);
}

#[test]
fn derives_numeric_post_id_and_rejects_unsafe_or_malformed_urls() {
    let normalized =
        normalize_share_url(&Url::parse("https://www.coolapk.com/feed/00070163953").unwrap())
            .unwrap();
    assert_eq!(normalized.post_id, "70163953");
    assert_eq!(normalized.canonical_url.as_str(), FEED_URL);

    for raw in [
        "https://www.coolapk.com/feed/abc",
        "https://www.coolapk.com/feed/",
        "https://www.coolapk.com/x/70163953",
        "https://www.coolapk.com/feed/70163953/extra",
        "https://www.coolapk.com.evil.test/feed/70163953",
        "https://www.coolapk.com./feed/70163953",
        "https://user@jandan.net/feed/70163953",
        "https://www.coolapk.com:8443/feed/70163953",
        "ftp://www.coolapk.com/feed/70163953",
        "https://www.coolapk.com/feed/123456789012345678901",
    ] {
        let url = Url::parse(raw).expect("test URL must parse");
        assert!(
            normalize_share_url(&url).is_err(),
            "expected rejection for {raw}"
        );
    }
    assert!(matches!(
        extract_share_url("https://www.example.com/feed/70163953"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_article_style_posts_with_ordered_deduplicated_images() {
    let post = build(ARTICLE_FIXTURE, FEED_URL, "70163953", true).expect("article fixture");
    assert_eq!(post.platform, PlatformId::Coolapk);
    // Fixture includes a `.gif` entry, which is classified as Animation -> Mixed.
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.title.as_deref(), Some("示例酷安圖文"));

    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://image.coolapk.com/feed/2026/one@1080x1920.jpg",
            "https://image.coolapk.com/feed/2026/two.png",
            "https://image.coolapk.com/feed/2026/three.gif",
            "https://image.coolapk.com/feed/2026/five@720x1560.webp",
        ]
    );
    assert_eq!(post.cover_url.as_ref().map(Url::as_str), Some(urls[0]));

    let content = post.content.as_deref().expect("article Markdown content");
    assert!(content.contains("第一段正文內容。"), "content: {content}");
    assert!(content.contains("## 小標題"), "content: {content}");
    assert!(
        content.contains("![Image](https://image.coolapk.com/feed/2026/one@1080x1920.jpg)"),
        "content: {content}"
    );
    // The `.m.jpg` and `.s.jpg` renditions of the first image are the same
    // original, so it is emitted once.
    assert_eq!(
        content.matches("feed/2026/one@1080x1920.jpg").count(),
        1,
        "duplicate images must be emitted once"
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
fn parses_short_posts_and_uses_the_first_line_as_the_title() {
    let post = build(SHORT_FIXTURE, FEED_URL, "70163953", false).expect("short post fixture");
    assert_eq!(post.platform, PlatformId::Coolapk);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.title.as_deref(), Some("第一行標題"));

    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://image.coolapk.com/feed/2026/a.jpg",
            "https://image.coolapk.com/feed/2026/b.png",
        ]
    );
    assert_eq!(post.cover_url.as_ref().map(Url::as_str), Some(urls[0]));

    let content = post
        .content
        .as_deref()
        .expect("short post Markdown content");
    assert!(content.contains("第一行標題"), "content: {content}");
    assert!(content.contains("第二段正文內容。"), "content: {content}");
    assert!(
        content.contains("![Image](https://image.coolapk.com/feed/2026/a.jpg)"),
        "content: {content}"
    );
    assert!(
        content.contains("![Image](https://image.coolapk.com/feed/2026/b.png)"),
        "content: {content}"
    );
    assert!(
        !content.contains("ignored.example")
            && !content.contains("unreviewed.example.com")
            && !content.contains("data:image"),
        "unreviewed or placeholder images leaked into the content"
    );
}

/// Live pages reference downscaled derivative renditions of an image (`.m.jpg`,
/// `.s.jpg`, `.m.webp`, `.s.webp`). Both the Markdown link and the media source
/// must point at the original: the downloader rewrites a link to a saved file
/// only when it is identical to the source it downloaded.
#[test]
fn downloads_the_original_behind_derivative_renditions() {
    for (fixture, has_access_params) in [(ARTICLE_FIXTURE, true), (SHORT_FIXTURE, false)] {
        let post = build(fixture, FEED_URL, "70163953", has_access_params)
            .expect("fixture with derivative renditions");
        let content = post.content.as_deref().expect("Markdown content");

        for source in post.media_sources() {
            let url = source.url.as_str();
            assert!(
                ![".m.jpg", ".s.jpg", ".m.webp", ".s.webp"]
                    .iter()
                    .any(|suffix| url.ends_with(suffix)),
                "derivative rendition kept as a media source: {url}"
            );
            assert!(
                content.contains(&format!("![Image]({url})")),
                "Markdown link and media source differ: {url}"
            );
        }
        assert!(
            ![".m.jpg", ".s.jpg", ".m.webp", ".s.webp"]
                .iter()
                .any(|suffix| content.contains(suffix)),
            "derivative rendition leaked into the content: {content}"
        );
    }
}

#[test]
fn strips_only_known_derivative_suffixes() {
    for (path, expected) in [
        // The page references a downscaled rendition of the original.
        (
            "/feed/2026/a@2160x3840.jpg.m.jpg",
            "/feed/2026/a@2160x3840.jpg",
        ),
        ("/feed/2026/a.jpg.s.jpg", "/feed/2026/a.jpg"),
        (
            "/feed/2026/a@1080x1920.webp.m.webp",
            "/feed/2026/a@1080x1920.webp",
        ),
        ("/feed/2026/a.webp.s.webp", "/feed/2026/a.webp"),
        // Only the outer rendition is removed.
        ("/feed/2026/a.jpg.m.jpg.m.jpg", "/feed/2026/a.jpg.m.jpg"),
        // Unknown renditions and plain names are left alone: guessing here
        // would turn a working derivative into a missing original.
        ("/feed/2026/a.jpg.m.png", "/feed/2026/a.jpg.m.png"),
        ("/feed/2026/a.jpg.M.JPG", "/feed/2026/a.jpg.M.JPG"),
        ("/feed/2026/m.jpg", "/feed/2026/m.jpg"),
        ("/feed/2026/a.jpg", "/feed/2026/a.jpg"),
        ("/feed/2026/a.jpg.m.jpg/", "/feed/2026/a.jpg.m.jpg/"),
        ("/.m.jpg", "/.m.jpg"),
    ] {
        assert_eq!(original_media_path(path), expected, "{path}");
    }
}

#[test]
fn parses_text_only_posts_as_rich_text() {
    let post = build(TEXT_ONLY_FIXTURE, FEED_URL, "70163953", false)
        .expect("text-only post should resolve");
    assert_eq!(post.kind, ContentKind::RichText);
    assert!(post.media.is_empty());
    assert!(post.content.as_deref().unwrap().contains("只有文字"));
}

#[test]
fn returns_not_found_without_access_parameters_when_content_is_missing() {
    let error = build(MISSING_CONTAINER_FIXTURE, FEED_URL, "70163953", false)
        .expect_err("restricted post without access parameters");
    assert!(matches!(error, Error::NotFound));
}

#[test]
fn returns_upstream_changed_for_a_missing_container_with_access_parameters() {
    let error = build(MISSING_CONTAINER_FIXTURE, FEED_URL, "70163953", true)
        .expect_err("missing container should be an upstream change");
    assert!(matches!(error, Error::UpstreamChanged));
}

#[test]
fn access_parameters_never_reach_the_canonical_url_or_debug_output() {
    let normalized = normalize_share_url(
        &Url::parse("https://www.coolapk.com/feed/70163953?shareKey=SECRET-VALUE&s=TOKEN-VALUE")
            .unwrap(),
    )
    .expect("signed feed URL");
    assert_eq!(normalized.canonical_url.as_str(), FEED_URL);
    assert!(normalized.request_url.as_str().contains("SECRET-VALUE"));

    let post = build_post(
        ARTICLE_FIXTURE,
        normalized.canonical_url,
        normalized.post_id,
        normalized.has_access_params,
    )
    .expect("article fixture");
    let debug = format!("{post:?}");
    assert!(!debug.contains("SECRET-VALUE"));
    assert!(!debug.contains("TOKEN-VALUE"));
    assert!(!post.canonical_url.as_str().contains("shareKey"));

    let error = build(MISSING_CONTAINER_FIXTURE, FEED_URL, "70163953", true)
        .expect_err("missing container");
    let error_debug = format!("{error:?}");
    assert!(!error_debug.contains("SECRET-VALUE"));
    assert!(!error_debug.contains("TOKEN-VALUE"));
}

#[test]
fn maps_upstream_statuses() {
    assert!(map_status(StatusCode::OK).is_ok());
    assert!(matches!(
        map_status(StatusCode::NOT_FOUND),
        Err(Error::NotFound)
    ));
    assert!(matches!(map_status(StatusCode::GONE), Err(Error::NotFound)));
    // A deleted or missing post is answered with HTTP 400, not 404.
    assert!(matches!(
        map_status(StatusCode::BAD_REQUEST),
        Err(Error::NotFound)
    ));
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
