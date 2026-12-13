use std::env;

use mogu::{
    PlatformId,
    model::ContentKind,
    wechat_article::{
        REVIEWED_WECHAT_ARTICLE_MEDIA_HOSTS, WechatArticleResolver, extract_share_url,
    },
};

const SAMPLE_SHARE_URL: &str = "https://mp.weixin.qq.com/s/AbCdEf123456";

#[test]
fn extracts_wechat_article_share_text_without_network_access() {
    let url = extract_share_url(&format!("看看这篇文章 {SAMPLE_SHARE_URL}】"))
        .expect("WeChat article URL extraction");

    assert_eq!(url.as_str(), SAMPLE_SHARE_URL);
}

#[tokio::test]
#[ignore = "requires network access to mp.weixin.qq.com and WECHAT_ARTICLE_URL"]
async fn resolves_wechat_article_sample() {
    let share = env::var("WECHAT_ARTICLE_URL")
        .expect("WECHAT_ARTICLE_URL is required for this ignored live test");

    let resolver = WechatArticleResolver::new().expect("WeChat article resolver");
    let post = resolver
        .resolve_text(&share)
        .await
        .expect("live WeChat article resolution failed");

    assert_eq!(post.platform, PlatformId::WechatArticle);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert!(!post.post_id.trim().is_empty(), "missing post identifier");
    assert!(
        post.media_sources().next().is_some(),
        "resolved article has no images"
    );
    for source in post.media_sources() {
        assert_eq!(source.url.scheme(), "https", "media source must use HTTPS");
        assert!(
            source
                .url
                .host_str()
                .is_some_and(|host| REVIEWED_WECHAT_ARTICLE_MEDIA_HOSTS.contains(&host)),
            "media source host is not allowlisted"
        );
    }
    if let Some(content) = post.content.as_deref() {
        assert!(!content.trim().is_empty(), "article text is blank");
        assert!(
            content.contains("!["),
            "article text should keep inline image positions"
        );
    }
}
