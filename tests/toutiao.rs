use std::env;

use mogu::{
    PlatformId,
    model::ContentKind,
    toutiao::{REVIEWED_TOUTIAO_MEDIA_HOSTS, ToutiaoResolver, extract_share_url},
};

const SAMPLE_SHARE_URL: &str = "https://www.toutiao.com/article/7714217577257386559/";

#[test]
fn extracts_toutiao_share_text_without_network_access() {
    let article = extract_share_url(&format!("看看這個 {SAMPLE_SHARE_URL}】"))
        .expect("Toutiao article URL extraction");
    assert_eq!(article.as_str(), SAMPLE_SHARE_URL);

    let video = extract_share_url("https://m.toutiao.com/video/7273709263993471547/")
        .expect("Toutiao video URL extraction");
    assert_eq!(
        video.as_str(),
        "https://www.toutiao.com/video/7273709263993471547/"
    );
}

#[test]
fn rejects_toutiao_ids_glued_to_extra_characters() {
    // An over-long id must not be truncated to a different article's id.
    for raw in [
        "https://www.toutiao.com/article/7714217577257386559abc",
        "https://m.toutiao.com/video/7273709263993471547x",
    ] {
        assert!(
            extract_share_url(raw).is_err(),
            "expected rejection for {raw}"
        );
    }
}

#[tokio::test]
#[ignore = "requires network access to m.toutiao.com and TOUTIAO_URL"]
async fn resolves_toutiao_sample() {
    let share =
        env::var("TOUTIAO_URL").expect("TOUTIAO_URL is required for this ignored live test");

    let resolver = ToutiaoResolver::new().expect("Toutiao resolver");
    let post = resolver
        .resolve_text(&share)
        .await
        .expect("live Toutiao resolution failed");

    assert_eq!(post.platform, PlatformId::Toutiao);
    assert!(matches!(
        post.kind,
        ContentKind::Video | ContentKind::ImageSet | ContentKind::Mixed
    ));
    assert!(
        !post.post_id.trim().is_empty(),
        "missing content identifier"
    );
    assert!(
        post.media_sources().next().is_some(),
        "resolved content has no media"
    );
    for source in post.media_sources() {
        assert_eq!(source.url.scheme(), "https", "media source must use HTTPS");
        assert!(
            source.url.host_str().is_some_and(|host| {
                REVIEWED_TOUTIAO_MEDIA_HOSTS
                    .iter()
                    .any(|reviewed| host.eq_ignore_ascii_case(reviewed))
            }),
            "media source host is not allowlisted"
        );
    }
}
