use serde_json::Value;
use url::Url;

use crate::{ContentKind, CredentialStatus, Error, MediaItem, PlatformId};

use super::{
    ThreadsResolver, extract_share_url,
    parse::parse_graphql_post,
    share::{extract_shortcode, shortcode_to_pk},
};

const CAROUSEL_FIXTURE: &str = include_str!("../../../tests/fixtures/threads/carousel_mixed.json");
const TEXT_ONLY_FIXTURE: &str = include_str!("../../../tests/fixtures/threads/text_only.json");
const VIDEO_SINGLE_FIXTURE: &str =
    include_str!("../../../tests/fixtures/threads/video_single.json");
const EMPTY_EDGES_FIXTURE: &str = include_str!("../../../tests/fixtures/threads/empty_edges.json");

#[test]
fn extracts_threads_com_and_net_urls_and_decodes_pk() {
    let post = extract_share_url("https://www.threads.net/@zuck/post/DhD-7YKEjlC?xmt=1").unwrap();
    assert_eq!(
        post.as_str(),
        "https://www.threads.com/@zuck/post/DhD-7YKEjlC"
    );
    assert_eq!(extract_shortcode(&post).as_deref(), Some("DhD-7YKEjlC"));

    assert_eq!(shortcode_to_pk("B").unwrap(), 1);
    assert_eq!(shortcode_to_pk("BA").unwrap(), 64);

    assert!(matches!(
        extract_share_url("https://www.threads.com/@zuck"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_carousel_video_and_text_only_fixtures() {
    let url = Url::parse("https://www.threads.com/@zuck/post/DhD-7YKEjlC").unwrap();
    let carousel: Value = serde_json::from_str(CAROUSEL_FIXTURE).unwrap();
    let post = parse_graphql_post(&url, "DhD-7YKEjlC", &carousel).unwrap();
    assert_eq!(post.platform, PlatformId::Threads);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.media.len(), 2);
    assert!(matches!(post.media[0], MediaItem::Image { .. }));
    assert!(matches!(post.media[1], MediaItem::Video { .. }));
    assert_eq!(post.title.as_deref(), Some("Threads carousel caption"));

    let vid_val: Value = serde_json::from_str(VIDEO_SINGLE_FIXTURE).unwrap();
    let vid = parse_graphql_post(&url, "C8vid", &vid_val).unwrap();
    assert_eq!(vid.kind, ContentKind::Video);
    assert!(vid.cover_url.is_some());

    let text_val: Value = serde_json::from_str(TEXT_ONLY_FIXTURE).unwrap();
    let text_post = parse_graphql_post(&url, "C8txt", &text_val).unwrap();
    assert_eq!(text_post.kind, ContentKind::Text);
    assert_eq!(text_post.content.as_deref(), Some("Pure text thread post"));
}

#[test]
fn handles_empty_edges_and_graphql_errors() {
    let url = Url::parse("https://www.threads.com/@zuck/post/C8missing").unwrap();
    let empty: Value = serde_json::from_str(EMPTY_EDGES_FIXTURE).unwrap();
    assert!(matches!(
        parse_graphql_post(&url, "C8missing", &empty),
        Err(Error::NotFound)
    ));

    let err_payload = serde_json::json!({"errors": [{"message": "Rate limited"}]});
    assert!(matches!(
        parse_graphql_post(&url, "C8err", &err_payload),
        Err(Error::UpstreamChanged)
    ));
}

#[test]
fn resolver_reports_credential_status_and_redacts_debug() {
    let resolver = ThreadsResolver::with_cookie("sessionid=thread_secret").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    let dbg = format!("{resolver:?}");
    assert!(!dbg.contains("thread_secret"));
}
