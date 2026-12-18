use mogu::{PlatformId, TwitterResolver};

#[test]
fn extracts_twitter_share_text_without_network_access() {
    let url = mogu::twitter::extract_share_url(
        "https://fixupx.com/rustlang/status/1800000000000000001?s=20",
    )
    .expect("twitter url");
    assert_eq!(
        url.as_str(),
        "https://x.com/rustlang/status/1800000000000000001"
    );
}

#[tokio::test]
#[ignore = "requires network access to api.twitter.com and TWITTER_URL"]
async fn resolves_twitter_sample() {
    let url = std::env::var("TWITTER_URL").expect("set TWITTER_URL");
    let resolver = TwitterResolver::new().expect("resolver");
    let post = resolver.resolve_text(&url).await.expect("resolve twitter");
    assert_eq!(post.platform, PlatformId::Twitter);
}
