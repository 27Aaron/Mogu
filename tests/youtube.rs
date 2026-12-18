use mogu::{PlatformId, YouTubeResolver};

#[test]
fn extracts_youtube_share_text_without_network_access() {
    let url = mogu::youtube::extract_share_url(
        "Check https://m.youtube.com/watch?v=dQw4w9WgXcQ&si=tracking123",
    )
    .expect("youtube share url");
    assert_eq!(url.as_str(), "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
}

#[tokio::test]
#[ignore = "requires network access to youtube.com and YOUTUBE_URL"]
async fn resolves_youtube_sample() {
    let url = std::env::var("YOUTUBE_URL").expect("set YOUTUBE_URL");
    let resolver = YouTubeResolver::new().expect("resolver");
    let post = resolver.resolve_text(&url).await.expect("resolve youtube");
    assert_eq!(post.platform, PlatformId::Youtube);
}
