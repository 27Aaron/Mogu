use mogu::{PlatformId, XiaoheiheResolver};

#[test]
fn extracts_xiaoheihe_share_text_without_network_access() {
    let url = mogu::xiaoheihe::extract_share_url(
        "https://api.xiaoheihe.cn/v3/bbs/app/api/web/share?link_id=123456789",
    )
    .expect("xiaoheihe url");
    assert!(url.as_str().contains("link_id=123456789"));
}

#[tokio::test]
#[ignore = "requires network access to api.xiaoheihe.cn and XIAOHEIHE_URL"]
async fn resolves_xiaoheihe_sample() {
    let url = std::env::var("XIAOHEIHE_URL").expect("set XIAOHEIHE_URL");
    let resolver = XiaoheiheResolver::new().expect("resolver");
    let post = resolver
        .resolve_text(&url)
        .await
        .expect("resolve xiaoheihe");
    assert_eq!(post.platform, PlatformId::Xiaoheihe);
}
