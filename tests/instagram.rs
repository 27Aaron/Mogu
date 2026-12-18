use mogu::{InstagramResolver, PlatformId};

#[test]
fn extracts_instagram_share_text_without_network_access() {
    let url = mogu::instagram::extract_share_url(
        "https://www.instagram.com/reel/C5xyz12345/?igsh=abc123",
    )
    .expect("instagram url");
    assert_eq!(url.as_str(), "https://www.instagram.com/reel/C5xyz12345/");
}

#[tokio::test]
#[ignore = "requires network access to www.instagram.com and INSTAGRAM_URL"]
async fn resolves_instagram_sample() {
    let url = std::env::var("INSTAGRAM_URL").expect("set INSTAGRAM_URL");
    let resolver = match std::env::var("INSTAGRAM_COOKIE") {
        Ok(cookie) if !cookie.trim().is_empty() => {
            InstagramResolver::with_cookie(cookie).expect("resolver")
        }
        _ => InstagramResolver::new().expect("resolver"),
    };
    let post = resolver
        .resolve_text(&url)
        .await
        .expect("resolve instagram");
    assert_eq!(post.platform, PlatformId::Instagram);
}
