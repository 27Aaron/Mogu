use std::env;

use mogu::{
    PlatformId,
    jandan::{JandanResolver, REVIEWED_JANDAN_MEDIA_HOSTS, extract_share_url},
    model::ContentKind,
};

const SAMPLE_SHARE_URL: &str = "https://jandan.net/p/124561";

#[test]
fn extracts_jandan_share_text_without_network_access() {
    let url = extract_share_url(&format!("看看這個 {SAMPLE_SHARE_URL}】"))
        .expect("Jandan URL extraction");

    assert_eq!(url.as_str(), SAMPLE_SHARE_URL);
}

#[tokio::test]
#[ignore = "requires network access to jandan.net and JANDAN_URL"]
async fn resolves_jandan_sample() {
    let share = env::var("JANDAN_URL").expect("JANDAN_URL is required for this ignored live test");

    let resolver = JandanResolver::new().expect("Jandan resolver");
    let post = resolver
        .resolve_text(&share)
        .await
        .expect("live Jandan resolution failed");

    assert_eq!(post.platform, PlatformId::Jandan);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert!(!post.post_id.trim().is_empty(), "missing post identifier");
    assert!(
        post.media_sources().next().is_some(),
        "resolved post has no images"
    );
    for source in post.media_sources() {
        assert_eq!(source.url.scheme(), "https", "media source must use HTTPS");
        let host = source.url.host_str().expect("media source host");
        assert!(
            is_reviewed_media_host(host),
            "media source host is not allowlisted"
        );
    }
    if let Some(content) = post.content.as_deref() {
        assert!(!content.trim().is_empty(), "post text is blank");
        assert!(
            content.contains("!["),
            "post text should keep inline image positions"
        );
    }
}

fn is_reviewed_media_host(host: &str) -> bool {
    REVIEWED_JANDAN_MEDIA_HOSTS.iter().any(|rule| {
        if let Some(suffix) = rule.strip_prefix('.') {
            host.len() > suffix.len()
                && host
                    .get(host.len() - suffix.len()..)
                    .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
                && host.as_bytes().get(host.len() - suffix.len() - 1) == Some(&b'.')
        } else {
            host.eq_ignore_ascii_case(rule)
        }
    })
}
