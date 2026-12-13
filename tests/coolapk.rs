use std::env;

use mogu::{
    PlatformId,
    coolapk::{CoolapkResolver, REVIEWED_COOLAPK_MEDIA_HOSTS, extract_share_url},
    model::ContentKind,
};

const SAMPLE_SHARE_URL: &str = "https://www.coolapk.com/feed/70163953";

#[test]
fn extracts_coolapk_share_text_without_network_access() {
    let url = extract_share_url(&format!("看看这个 {SAMPLE_SHARE_URL}】"))
        .expect("Coolapk URL extraction");

    assert_eq!(url.as_str(), SAMPLE_SHARE_URL);
}

#[tokio::test]
#[ignore = "requires network access to www.coolapk.com and COOLAPK_URL"]
async fn resolves_coolapk_sample() {
    let share =
        env::var("COOLAPK_URL").expect("COOLAPK_URL is required for this ignored live test");

    let resolver = CoolapkResolver::new().expect("Coolapk resolver");
    let post = resolver
        .resolve_text(&share)
        .await
        .expect("live Coolapk resolution failed");

    assert_eq!(post.platform, PlatformId::Coolapk);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert!(!post.post_id.trim().is_empty(), "missing post identifier");
    assert!(
        post.media_sources().next().is_some(),
        "resolved post has no images"
    );
    for source in post.media_sources() {
        assert_eq!(source.url.scheme(), "https", "media source must use HTTPS");
        assert!(
            source.url.host_str().is_some_and(|host| {
                REVIEWED_COOLAPK_MEDIA_HOSTS
                    .iter()
                    .any(|reviewed| host.eq_ignore_ascii_case(reviewed))
            }),
            "media source host is not allowlisted"
        );
    }
    if let Some(content) = post.content.as_deref() {
        assert!(!content.trim().is_empty(), "post text is blank");
    }
}
