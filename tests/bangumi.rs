use mogu::{BangumiResolver, PlatformId};

#[test]
fn extracts_bangumi_share_text_without_network_access() {
    let url = mogu::bangumi::extract_share_url("https://chii.in/rakuen/topic/group/123456")
        .expect("bangumi url");
    assert_eq!(url.as_str(), "https://bgm.tv/group/topic/123456");
}

#[tokio::test]
#[ignore = "requires network access to next.bgm.tv and BANGUMI_URL"]
async fn resolves_bangumi_sample() {
    let url = std::env::var("BANGUMI_URL").expect("set BANGUMI_URL");
    let resolver = BangumiResolver::new().expect("resolver");
    let post = resolver.resolve_text(&url).await.expect("resolve bangumi");
    assert_eq!(post.platform, PlatformId::Bangumi);
}
