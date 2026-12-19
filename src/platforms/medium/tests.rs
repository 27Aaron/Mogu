use serde_json::Value;
use url::Url;

use crate::{ContentKind, Error, PlatformId};

use super::{extract_share_url, parse::parse_graphql_post, share::extract_post_id};

const RICH_FIXTURE: &str = include_str!("../../../tests/fixtures/medium/article_rich.json");
const TEXT_ONLY_FIXTURE: &str =
    include_str!("../../../tests/fixtures/medium/article_text_only.json");
const NOT_FOUND_FIXTURE: &str =
    include_str!("../../../tests/fixtures/medium/article_not_found.json");

#[test]
fn extracts_medium_custom_subdomain_and_post_ids() {
    let url = extract_share_url(
        "https://blog.medium.com/building-fast-tools-in-rust-a1b2c3d4e5f6?source=rss",
    )
    .unwrap();
    assert_eq!(
        url.as_str(),
        "https://blog.medium.com/building-fast-tools-in-rust-a1b2c3d4e5f6"
    );
    assert_eq!(extract_post_id(&url).as_deref(), Some("a1b2c3d4e5f6"));

    let pub_url = extract_share_url(
        "https://medium.com/better-programming/typescript-with-go-rust-errors-da0e43ce5f78?source=topic_portal",
    )
    .unwrap();
    assert_eq!(extract_post_id(&pub_url).as_deref(), Some("da0e43ce5f78"));

    for bad in [
        "https://medium.com/@author",
        "https://medium.com/tag/rust",
        "https://example.com/article-a1b2c3d4e5f6",
    ] {
        assert!(
            matches!(extract_share_url(bad), Err(Error::UnsupportedUrl)),
            "{bad}"
        );
    }
}

#[test]
fn renders_utf16_markups_lists_code_quotes_and_images_from_fixture() {
    let url = Url::parse("https://medium.com/p/a1b2c3d4e5f6").unwrap();
    let payload: Value = serde_json::from_str(RICH_FIXTURE).unwrap();
    let post = parse_graphql_post(&url, "a1b2c3d4e5f6", &payload).unwrap();
    assert_eq!(post.platform, PlatformId::Medium);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.media.len(), 1);
    let md = post.content.as_deref().unwrap();
    assert!(md.contains("🦀 **Rust** & `cargo`"));
    assert!(md.contains("![](https://miro.medium.com/v2/1*abc.png)\n*Architecture diagram*"));
    assert!(md.contains("```rust\nfn main() {}\n```"));
    assert!(md.contains("> Zero-cost abstractions"));
    assert!(md.contains("- Fast\n- Safe"));
    assert!(md.contains("1. Step one\n2. Step two"));
}

#[test]
fn parses_text_only_and_not_found_fixtures() {
    let url = Url::parse("https://medium.com/p/001122334455").unwrap();
    let text_val: Value = serde_json::from_str(TEXT_ONLY_FIXTURE).unwrap();
    let text_post = parse_graphql_post(&url, "001122334455", &text_val).unwrap();
    assert_eq!(text_post.kind, ContentKind::RichText);
    assert!(text_post.media.is_empty());
    assert!(
        text_post
            .content
            .as_deref()
            .unwrap()
            .contains("[Reference](https://www.rust-lang.org/)")
    );

    let missing_val: Value = serde_json::from_str(NOT_FOUND_FIXTURE).unwrap();
    assert!(matches!(
        parse_graphql_post(&url, "missing", &missing_val),
        Err(Error::NotFound)
    ));
}
