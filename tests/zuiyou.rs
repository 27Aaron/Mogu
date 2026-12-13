use std::env;

use mogu::{
    PlatformId,
    model::ContentKind,
    zuiyou::{REVIEWED_ZUIYOU_MEDIA_HOSTS, ZuiyouResolver, extract_share_url},
};

const SAMPLE_SHARE_URL: &str = "https://share.xiaochuankeji.cn/hybrid/share/post?pid=423835942";

#[test]
fn extracts_zuiyou_share_text_without_network_access() {
    let share = extract_share_url(&format!(
        "看看這個 {SAMPLE_SHARE_URL}&vid=2542343457&zy_to=applink】"
    ))
    .expect("Zuiyou share URL extraction");
    assert_eq!(share.as_str(), SAMPLE_SHARE_URL);

    let short = extract_share_url("https://s.izuiyou.com/s/AbC_-123/")
        .expect("Zuiyou short URL extraction");
    assert_eq!(short.as_str(), "https://s.izuiyou.com/s/AbC_-123");
}

#[tokio::test]
#[ignore = "requires network access to share.xiaochuankeji.cn and ZUIYOU_URL"]
async fn resolves_zuiyou_sample() {
    let share = env::var("ZUIYOU_URL").expect("ZUIYOU_URL is required for this ignored live test");

    let resolver = ZuiyouResolver::new().expect("Zuiyou resolver");
    let post = resolver
        .resolve_text(&share)
        .await
        .expect("live Zuiyou resolution failed");

    assert_eq!(post.platform, PlatformId::Zuiyou);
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
                REVIEWED_ZUIYOU_MEDIA_HOSTS
                    .iter()
                    .any(|reviewed| host.eq_ignore_ascii_case(reviewed))
            }),
            "media source host is not allowlisted"
        );
    }
}
