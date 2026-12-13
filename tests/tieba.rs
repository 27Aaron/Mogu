use std::env;

use mogu::{
    PlatformId,
    model::ContentKind,
    tieba::{REVIEWED_TIEBA_MEDIA_HOSTS, TiebaResolver, extract_share_url},
};

const SAMPLE_SHARE_URL: &str = "https://tieba.baidu.com/p/9939510114";

#[test]
fn extracts_tieba_share_text_without_network_access() {
    let url = extract_share_url(&format!("看看這個 {SAMPLE_SHARE_URL}?pn=2】"))
        .expect("Tieba URL extraction");

    assert_eq!(url.as_str(), SAMPLE_SHARE_URL);
}

#[tokio::test]
#[ignore = "requires network access to tieba.baidu.com and TIEBA_URL"]
async fn resolves_tieba_sample() {
    let share = env::var("TIEBA_URL").expect("TIEBA_URL is required for this ignored live test");

    let resolver = TiebaResolver::new().expect("Tieba resolver");
    let post = resolver
        .resolve_text(&share)
        .await
        .expect("live Tieba resolution failed");

    assert_eq!(post.platform, PlatformId::Tieba);
    assert!(matches!(
        post.kind,
        ContentKind::Video | ContentKind::ImageSet
    ));
    assert!(!post.post_id.trim().is_empty(), "missing thread identifier");
    assert!(
        post.media_sources().next().is_some(),
        "resolved thread has no media"
    );
    for source in post.media_sources() {
        assert_eq!(source.url.scheme(), "https", "media source must use HTTPS");
        assert!(
            source.url.host_str().is_some_and(|host| {
                REVIEWED_TIEBA_MEDIA_HOSTS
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
