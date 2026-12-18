use mogu::{PlatformId, TikTokResolver};

#[test]
fn extracts_tiktok_share_text_without_network_access() {
    let url = mogu::tiktok::extract_share_url(
        "https://www.tiktok.com/@creator/video/7312345678901234567?is_from_webapp=1",
    )
    .expect("tiktok url");
    assert_eq!(
        url.as_str(),
        "https://www.tiktok.com/@creator/video/7312345678901234567"
    );
}

#[tokio::test]
#[ignore = "requires network access to tiktok.com and TIKTOK_URL"]
async fn resolves_tiktok_sample() {
    let url = std::env::var("TIKTOK_URL").expect("set TIKTOK_URL");
    let resolver = TikTokResolver::new().expect("resolver");
    let post = resolver.resolve_text(&url).await.expect("resolve tiktok");
    assert_eq!(post.platform, PlatformId::Tiktok);
}
