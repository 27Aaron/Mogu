use mogu::{PlatformId, ZhihuResolver};

#[test]
fn extracts_zhihu_share_text_without_network_access() {
    let url = mogu::zhihu::extract_share_url(
        "https://www.zhihu.com/question/12345/answer/67890?utm_source=copy",
    )
    .expect("zhihu url");
    assert_eq!(
        url.as_str(),
        "https://www.zhihu.com/question/12345/answer/67890"
    );
}

#[tokio::test]
#[ignore = "requires network access to www.zhihu.com, ZHIHU_COOKIE, and ZHIHU_URL"]
async fn resolves_zhihu_sample() {
    let url = std::env::var("ZHIHU_URL").expect("set ZHIHU_URL");
    let cookie = std::env::var("ZHIHU_COOKIE").expect("set ZHIHU_COOKIE");
    let resolver = ZhihuResolver::with_cookie(cookie).expect("resolver");
    let post = resolver.resolve_text(&url).await.expect("resolve zhihu");
    assert_eq!(post.platform, PlatformId::Zhihu);
}
