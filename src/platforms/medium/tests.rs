use url::Url;

use crate::{ContentKind, Error, PlatformId};

use super::{extract_share_url, parse::parse_graphql_post, share::extract_post_id};

#[test]
fn extracts_medium_article_urls_and_hex_ids() {
    let url = extract_share_url(
        "https://blog.medium.com/building-fast-tools-in-rust-a1b2c3d4e5f6?source=rss",
    )
    .unwrap();
    assert_eq!(
        url.as_str(),
        "https://blog.medium.com/building-fast-tools-in-rust-a1b2c3d4e5f6"
    );
    assert_eq!(extract_post_id(&url).as_deref(), Some("a1b2c3d4e5f6"));

    assert!(matches!(
        extract_share_url("https://medium.com/@author"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn renders_medium_paragraphs_markups_and_images() {
    let url = Url::parse("https://medium.com/p/a1b2c3d4e5f6").unwrap();
    let payload = serde_json::json!([{
        "data": {
            "post": {
                "title": "Rust Guide",
                "content": {
                    "bodyModel": {
                        "paragraphs": [
                            {"type": "H2", "text": "Rust Guide", "markups": []},
                            {"type": "P", "text": "Hello Rust world", "markups": [{"type": "STRONG", "start": 6, "end": 10}]},
                            {"type": "IMG", "text": "Diagram", "metadata": {"id": "1*abc.png", "originalWidth": 1200, "originalHeight": 630}},
                            {"type": "PRE", "text": "fn main() {}", "codeBlockMetadata": {"lang": "rust"}},
                            {"type": "ULI", "text": "First", "markups": []},
                            {"type": "ULI", "text": "Second", "markups": []}
                        ]
                    }
                }
            }
        }
    }]);
    let post = parse_graphql_post(&url, "a1b2c3d4e5f6", &payload).unwrap();
    assert_eq!(post.platform, PlatformId::Medium);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.media.len(), 1);
    let md = post.content.as_deref().unwrap();
    assert!(md.contains("Hello **Rust** world"));
    assert!(md.contains("![](https://miro.medium.com/v2/1*abc.png)\n*Diagram*"));
    assert!(md.contains("```rust\nfn main() {}\n```"));
    assert!(md.contains("- First\n- Second"));
}
