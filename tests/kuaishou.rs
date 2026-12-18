use mogu::{KuaishouResolver, PlatformId};

#[test]
fn extracts_kuaishou_share_text_without_network_access() {
    let url = mogu::kuaishou::extract_share_url("https://www.kuaishou.com/short-video/3xabcdef123")
        .expect("kuaishou url");
    assert_eq!(
        url.as_str(),
        "https://www.kuaishou.com/short-video/3xabcdef123"
    );
}

#[tokio::test]
#[ignore = "requires network access to kuaishou.com and KUAISHOU_URL"]
async fn resolves_kuaishou_sample() {
    let url = std::env::var("KUAISHOU_URL").expect("set KUAISHOU_URL");
    let resolver = KuaishouResolver::new().expect("resolver");
    let post = resolver.resolve_text(&url).await.expect("resolve kuaishou");
    assert_eq!(post.platform, PlatformId::Kuaishou);
}
