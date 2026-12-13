use std::env;

use mogu::{
    PlatformId,
    model::ContentKind,
    weibo::{REVIEWED_WEIBO_MEDIA_HOSTS, WeiboResolver, extract_share_url},
};

const SAMPLE_SHARE_URL: &str = "https://weibo.com/detail/4588187286771006";

#[test]
fn extracts_weibo_share_text_without_network_access() {
    let status = extract_share_url(&format!("看看這個 {SAMPLE_SHARE_URL}?from=page】"))
        .expect("Weibo status URL extraction");
    assert_eq!(status.as_str(), SAMPLE_SHARE_URL);

    let tv = extract_share_url("https://weibo.com/tv/show/1034:5307969483767845")
        .expect("Weibo TV URL extraction");
    assert_eq!(
        tv.as_str(),
        "https://weibo.com/tv/show/1034:5307969483767845"
    );
}

#[tokio::test]
#[ignore = "requires network access to weibo.com and WEIBO_URL"]
async fn resolves_weibo_sample() {
    let share = env::var("WEIBO_URL").expect("WEIBO_URL is required for this ignored live test");

    let resolver = WeiboResolver::new().expect("Weibo resolver");
    let post = resolver
        .resolve_text(&share)
        .await
        .expect("live Weibo resolution failed");

    assert_eq!(post.platform, PlatformId::Weibo);
    assert!(matches!(
        post.kind,
        ContentKind::Video | ContentKind::ImageSet | ContentKind::Mixed
    ));
    assert!(!post.post_id.trim().is_empty(), "missing post identifier");
    assert!(
        post.media_sources().next().is_some(),
        "resolved post has no media"
    );
    for source in post.media_sources() {
        assert_eq!(source.url.scheme(), "https", "media source must use HTTPS");
        assert!(
            source.url.host_str().is_some_and(|host| {
                REVIEWED_WEIBO_MEDIA_HOSTS
                    .iter()
                    .any(|reviewed| host.eq_ignore_ascii_case(reviewed))
            }),
            "media source host is not allowlisted"
        );
    }
}
