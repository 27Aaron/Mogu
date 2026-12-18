use mogu::{PlatformId, SnapchatResolver};

#[test]
fn extracts_snapchat_share_text_without_network_access() {
    let url = mogu::snapchat::extract_share_url(
        "https://www.snapchat.com/@creator/spotlight/W7_EDlXWTBiXAEEniNoMPwAAY?share=1",
    )
    .expect("snapchat share url");
    assert_eq!(
        url.as_str(),
        "https://www.snapchat.com/@creator/spotlight/W7_EDlXWTBiXAEEniNoMPwAAY"
    );
}

#[tokio::test]
#[ignore = "requires network access to snapchat.com and SNAPCHAT_URL"]
async fn resolves_snapchat_sample() {
    let url = std::env::var("SNAPCHAT_URL").expect("set SNAPCHAT_URL");
    let resolver = SnapchatResolver::new().expect("resolver");
    let post = resolver.resolve_text(&url).await.expect("resolve snapchat");
    assert_eq!(post.platform, PlatformId::Snapchat);
}
