use serde_json::Value;
use url::Url;

use crate::{ContentKind, CredentialStatus, Error, MediaItem, PlatformId};

use super::{TwitterResolver, extract_share_url, parse::parse_tweet_graphql};

const TWEET_MIXED_FIXTURE: &str = include_str!("../../../tests/fixtures/twitter/tweet_mixed.json");
const TWEET_VIDEO_FIXTURE: &str = include_str!("../../../tests/fixtures/twitter/tweet_video.json");
const TWEET_NOTE_FIXTURE: &str = include_str!("../../../tests/fixtures/twitter/tweet_note.json");
const X_ARTICLE_FIXTURE: &str = include_str!("../../../tests/fixtures/twitter/x_article.json");
const TWEET_TOMBSTONE_FIXTURE: &str =
    include_str!("../../../tests/fixtures/twitter/tweet_tombstone.json");

#[test]
fn normalizes_twitter_and_mirror_hosts_to_x_com() {
    let url =
        extract_share_url("https://fixupx.com/rustlang/status/1908479478159818903?s=20").unwrap();
    assert_eq!(
        url.as_str(),
        "https://x.com/rustlang/status/1908479478159818903"
    );

    let vx = extract_share_url("https://vxtwitter.com/user/status/123456").unwrap();
    assert_eq!(vx.as_str(), "https://x.com/user/status/123456");

    let article = extract_share_url("https://twitter.com/i/article/1900000000000000002").unwrap();
    assert_eq!(
        article.as_str(),
        "https://x.com/i/article/1900000000000000002"
    );

    assert!(matches!(
        extract_share_url("https://x.com/rustlang"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_mixed_media_and_expands_tco_links() {
    let url = Url::parse("https://x.com/rustlang/status/1800000000000000001").unwrap();
    let payload: Value = serde_json::from_str(TWEET_MIXED_FIXTURE).unwrap();
    let post = parse_tweet_graphql(&url, "1800000000000000001", &payload).unwrap();
    assert_eq!(post.platform, PlatformId::Twitter);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.content.as_deref(), Some("Check https://rust-lang.org"));
    assert!(matches!(post.media[0], MediaItem::Image { .. }));
    assert!(matches!(post.media[1], MediaItem::Animation { .. }));
}

#[test]
fn parses_video_variants_and_long_note_tweets() {
    let url = Url::parse("https://x.com/rustlang/status/1908479478159818904").unwrap();
    let vid_val: Value = serde_json::from_str(TWEET_VIDEO_FIXTURE).unwrap();
    let video = parse_tweet_graphql(&url, "1908479478159818904", &vid_val).unwrap();
    assert_eq!(video.kind, ContentKind::Video);
    let primary = video.primary_video().unwrap();
    assert_eq!(primary.bitrate_bps, Some(2_176_000));
    assert_eq!(primary.duration_secs, Some(32));
    assert_eq!(video.video_fallbacks().len(), 1);

    let note_val: Value = serde_json::from_str(TWEET_NOTE_FIXTURE).unwrap();
    let note = parse_tweet_graphql(&url, "1908479478159818903", &note_val).unwrap();
    assert_eq!(note.kind, ContentKind::Text);
    assert_eq!(
        note.content.as_deref(),
        Some("Full long-form note tweet pointing to https://www.rust-lang.org/community")
    );
}

#[test]
fn parses_x_article_draft_js_and_tombstone_errors() {
    let url = Url::parse("https://x.com/i/article/1900000000000000002").unwrap();
    let art_val: Value = serde_json::from_str(X_ARTICLE_FIXTURE).unwrap();
    let article = parse_tweet_graphql(&url, "1900000000000000002", &art_val).unwrap();
    assert_eq!(article.title.as_deref(), Some("My X Article"));
    assert_eq!(article.kind, ContentKind::ImageSet);
    let md = article.content.as_deref().unwrap();
    assert!(md.contains("# Intro"));
    assert!(md.contains("Hello **Rust** [link](https://www.rust-lang.org/)"));
    assert!(md.contains("- Bullet"));
    assert!(md.contains("1. Numbered"));

    let tomb: Value = serde_json::from_str(TWEET_TOMBSTONE_FIXTURE).unwrap();
    assert!(matches!(
        parse_tweet_graphql(&url, "missing", &tomb),
        Err(Error::LoginRequired)
    ));
}

#[test]
fn resolver_reports_credential_status_and_redacts_debug() {
    let resolver = TwitterResolver::with_cookie("ct0=abc; auth_token=def_secret").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    assert!(!format!("{resolver:?}").contains("def_secret"));
}

#[test]
fn parses_single_animated_gif_tweet() {
    let url = Url::parse("https://x.com/rustlang/status/1800000000000000009").unwrap();
    let mut payload: Value = serde_json::from_str(TWEET_MIXED_FIXTURE).unwrap();
    let media = payload
        .pointer_mut("/data/tweetResult/result/legacy/extended_entities/media")
        .and_then(Value::as_array_mut)
        .unwrap();
    media.retain(|entry| entry.get("type").and_then(Value::as_str) == Some("animated_gif"));
    assert_eq!(media.len(), 1);

    let post = parse_tweet_graphql(&url, "1800000000000000009", &payload).unwrap();
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.media.len(), 1);
    assert!(matches!(post.media[0], MediaItem::Animation { .. }));
}
