use std::env;

use mogu::{
    PlatformId,
    model::ContentKind,
    pipix::{PipixResolver, REVIEWED_PIPIX_MEDIA_HOSTS, extract_share_url},
};

const SAMPLE_SHARE_URL: &str = "https://h5.pipix.com/ppx/item/7023007472809941285";

#[test]
fn extracts_pipix_share_text_without_network_access() {
    let item = extract_share_url(&format!("看看這個 {SAMPLE_SHARE_URL}?app_id=1319】"))
        .expect("Pipix item URL extraction");
    assert_eq!(item.as_str(), SAMPLE_SHARE_URL);

    let short =
        extract_share_url("https://h5.pipix.com/s/JjDhKfn/").expect("Pipix short URL extraction");
    assert_eq!(short.as_str(), "https://h5.pipix.com/s/JjDhKfn");

    // `/item/<id>` is the landing page of a short link and names the same item.
    let landing = extract_share_url("https://h5.pipix.com/item/7023007472809941285?app_id=1319")
        .expect("Pipix landing URL extraction");
    assert_eq!(landing.as_str(), SAMPLE_SHARE_URL);
}

#[tokio::test]
#[ignore = "requires network access to h5.pipix.com and PIPIX_URL"]
async fn resolves_pipix_sample() {
    let share = env::var("PIPIX_URL").expect("PIPIX_URL is required for this ignored live test");

    let resolver = PipixResolver::new().expect("Pipix resolver");
    let post = resolver
        .resolve_text(&share)
        .await
        .expect("live Pipix resolution failed");

    assert_eq!(post.platform, PlatformId::Pipix);
    assert!(matches!(
        post.kind,
        ContentKind::Video | ContentKind::ImageSet
    ));
    assert!(!post.post_id.trim().is_empty(), "missing item identifier");
    assert!(
        post.media_sources().next().is_some(),
        "resolved post has no media"
    );
    for source in post.media_sources() {
        assert_eq!(source.url.scheme(), "https", "media source must use HTTPS");
        assert!(
            source.url.host_str().is_some_and(|host| {
                REVIEWED_PIPIX_MEDIA_HOSTS
                    .iter()
                    .any(|reviewed| host.eq_ignore_ascii_case(reviewed))
            }),
            "media source host is not allowlisted"
        );
    }
}
