use mogu::{PlatformId, XhsResolver};

#[test]
fn extracts_xhs_share_text_without_network_access() {
    let url = mogu::xhs::extract_share_url(
        "快來看看 http://xhslink.com/a/AbCdEf123456 複製這條訊息打開小紅書",
    )
    .expect("xhs url");
    assert_eq!(url.as_str(), "https://xhslink.com/a/AbCdEf123456");
}

#[tokio::test]
#[ignore = "requires network access to www.xiaohongshu.com and XHS_URL"]
async fn resolves_xhs_sample() {
    let url = std::env::var("XHS_URL").expect("set XHS_URL");
    let resolver = match std::env::var("XHS_COOKIE") {
        Ok(cookie) if !cookie.trim().is_empty() => {
            XhsResolver::with_cookie(cookie).expect("resolver")
        }
        _ => XhsResolver::new().expect("resolver"),
    };
    let post = resolver.resolve_text(&url).await.expect("resolve xhs");
    assert_eq!(post.platform, PlatformId::Xhs);
}
