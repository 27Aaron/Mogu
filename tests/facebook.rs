use mogu::{FacebookResolver, PlatformId};

#[test]
fn extracts_facebook_share_text_without_network_access() {
    let url = mogu::facebook::extract_share_url(
        "Watch https://www.facebook.com/watch/?v=1234567890&utm_source=copy",
    )
    .expect("facebook share url");
    assert_eq!(url.as_str(), "https://www.facebook.com/watch/?v=1234567890");
}

#[tokio::test]
#[ignore = "requires network access to facebook.com and FACEBOOK_URL"]
async fn resolves_facebook_sample() {
    let url = std::env::var("FACEBOOK_URL").expect("set FACEBOOK_URL");
    let resolver = FacebookResolver::new().expect("resolver");
    let post = resolver.resolve_text(&url).await.expect("resolve facebook");
    assert_eq!(post.platform, PlatformId::Facebook);
}
