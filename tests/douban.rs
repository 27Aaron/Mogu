use mogu::{DoubanResolver, PlatformId};

#[test]
fn extracts_douban_share_text_without_network_access() {
    let url = mogu::douban::extract_share_url("https://m.douban.com/group/topic/301234567/")
        .expect("douban url");
    assert_eq!(
        url.as_str(),
        "https://www.douban.com/group/topic/301234567/"
    );
}

#[tokio::test]
#[ignore = "requires network access to m.douban.com and DOUBAN_URL"]
async fn resolves_douban_sample() {
    let url = std::env::var("DOUBAN_URL").expect("set DOUBAN_URL");
    let resolver = DoubanResolver::new().expect("resolver");
    let post = resolver.resolve_text(&url).await.expect("resolve douban");
    assert_eq!(post.platform, PlatformId::Douban);
}
