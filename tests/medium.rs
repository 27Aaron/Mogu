use mogu::{MediumResolver, PlatformId};

#[test]
fn extracts_medium_share_text_without_network_access() {
    let url = mogu::medium::extract_share_url(
        "https://medium.com/@author/building-fast-parsers-1a2b3c4d5e6f?source=friends_link",
    )
    .expect("medium url");
    assert_eq!(
        url.as_str(),
        "https://medium.com/@author/building-fast-parsers-1a2b3c4d5e6f"
    );
}

#[tokio::test]
#[ignore = "requires network access to medium.com and MEDIUM_URL"]
async fn resolves_medium_sample() {
    let url = std::env::var("MEDIUM_URL").expect("set MEDIUM_URL");
    let resolver = MediumResolver::new().expect("resolver");
    let post = resolver.resolve_text(&url).await.expect("resolve medium");
    assert_eq!(post.platform, PlatformId::Medium);
}
