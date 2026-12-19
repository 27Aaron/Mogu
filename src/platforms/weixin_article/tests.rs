use url::Url;

use super::{
    parse::build_post,
    share::{extract_share_url, normalize_share_url},
};
use crate::{
    Error, PlatformId, Result,
    model::{ContentKind, ResolvedPost},
};

const ARTICLE_FIXTURE: &str = include_str!("../../../tests/fixtures/weixin_article/article.html");
const COVER_ONLY_FIXTURE: &str =
    include_str!("../../../tests/fixtures/weixin_article/cover_only.html");
const NO_IMAGE_FIXTURE: &str = include_str!("../../../tests/fixtures/weixin_article/no_image.html");
const MISSING_CONTAINER_FIXTURE: &str =
    include_str!("../../../tests/fixtures/weixin_article/missing_container.html");
const DELETED_FIXTURE: &str = include_str!("../../../tests/fixtures/weixin_article/deleted.html");
const DELETED_EMPTY_CONTAINER_FIXTURE: &str =
    include_str!("../../../tests/fixtures/weixin_article/deleted_empty_container.html");
const RATE_LIMITED_FIXTURE: &str =
    include_str!("../../../tests/fixtures/weixin_article/rate_limited.html");
const OG_TITLE_FIXTURE: &str = include_str!("../../../tests/fixtures/weixin_article/og_title.html");

const ARTICLE_URL: &str = "https://mp.weixin.qq.com/s/AbCdEf123456";
const QUERY_ARTICLE_URL: &str = "https://mp.weixin.qq.com/s?__biz=MzA5&mid=2650&idx=1&sn=deadbeef";

fn build(fixture: &str, raw: &str, post_id: &str) -> Result<ResolvedPost> {
    build_post(
        fixture,
        Url::parse(raw).expect("test URL must parse"),
        post_id.to_owned(),
    )
}

#[test]
fn extracts_both_article_url_forms_from_share_text() {
    let path = extract_share_url("看看這個 https://mp.weixin.qq.com/s/AbCdEf123456。 謝謝")
        .expect("path-form article URL");
    assert_eq!(path.as_str(), ARTICLE_URL);

    let query = extract_share_url(
        "https://mp.weixin.qq.com/s?__biz=MzA5&mid=2650&idx=1&sn=deadbeef&scene=27#rd",
    )
    .expect("query-form article URL");
    assert_eq!(query.as_str(), QUERY_ARTICLE_URL);
}

#[test]
fn upgrades_http_and_preserves_only_article_query_keys() {
    let http = extract_share_url("http://mp.weixin.qq.com/s/AbCdEf123456")
        .expect("http article URL is upgraded");
    assert_eq!(http.as_str(), ARTICLE_URL);

    let raw = Url::parse(
        "https://mp.weixin.qq.com/s?__biz=MzA5&mid=2650&idx=1&sn=deadbeef&chksm=xyz&scene=27&utm_source=copy#rd",
    )
    .unwrap();
    let normalized = normalize_share_url(&raw).expect("query article should normalize");
    assert_eq!(normalized.canonical_url.as_str(), QUERY_ARTICLE_URL);
    assert_eq!(normalized.post_id, "deadbeef");
}

#[test]
fn derives_post_id_from_path_token_then_sn_then_mid() {
    let token = normalize_share_url(&Url::parse(ARTICLE_URL).unwrap()).unwrap();
    assert_eq!(token.post_id, "AbCdEf123456");

    let sn = normalize_share_url(&Url::parse(QUERY_ARTICLE_URL).unwrap()).unwrap();
    assert_eq!(sn.post_id, "deadbeef");

    let mid =
        normalize_share_url(&Url::parse("https://mp.weixin.qq.com/s?__biz=MzA5&mid=2650").unwrap())
            .unwrap();
    assert_eq!(mid.post_id, "2650");
}

#[test]
fn rejects_unsafe_or_malformed_article_urls() {
    for raw in [
        "https://mp.weixin.qq.com.evil.test/s/AbCdEf123456",
        "https://mp.weixin.qq.com./s/AbCdEf123456",
        "https://user@mp.weixin.qq.com/s/AbCdEf123456",
        "https://mp.weixin.qq.com:8443/s/AbCdEf123456",
        "https://mp.weixin.qq.com/s/",
        "https://mp.weixin.qq.com/s/AbC",
        "https://mp.weixin.qq.com/s/AbCdEf123456/extra",
        "https://mp.weixin.qq.com/other/AbCdEf123456",
        "https://mp.weixin.qq.com/s?mid=2650&sn=deadbeef",
        "https://mp.weixin.qq.com/s?__biz=MzA5",
        "https://mp.weixin.qq.com/s?__biz=MzA5&mid=2650&mid=2651&sn=deadbeef",
        "ftp://mp.weixin.qq.com/s/AbCdEf123456",
    ] {
        let url = Url::parse(raw).expect("test URL must parse");
        assert!(
            normalize_share_url(&url).is_err(),
            "expected rejection for {raw}"
        );
    }
    assert!(matches!(
        extract_share_url("https://www.example.com/s/AbCdEf123456"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_ordered_deduplicated_images_and_keeps_cover_separate() {
    let post = build(ARTICLE_FIXTURE, ARTICLE_URL, "AbCdEf123456").expect("article fixture");
    assert_eq!(post.platform, PlatformId::WeixinArticle);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.title.as_deref(), Some("示例文章標題"));
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://mmbiz.qpic.cn/mmbiz_jpg/cover/0?wx_fmt=jpeg")
    );
    let content = post.content.as_deref().expect("article Markdown content");
    assert!(content.contains("## 小標題"), "content: {content}");
    assert!(content.contains("第一段正文內容。"), "content: {content}");
    assert!(
        content
            .contains("![Image](https://mmbiz.qpic.cn/mmbiz_jpg/one/640?wx_fmt=jpeg&from=appmsg)"),
        "content: {content}"
    );
    assert!(
        !content.contains("placeholder")
            && !content.contains("evil.example.com")
            && !content.contains("data:image"),
        "invalid or unreviewed images leaked into the article text"
    );

    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://mmbiz.qpic.cn/mmbiz_jpg/one/640?wx_fmt=jpeg&from=appmsg",
            "https://mmbiz.qpic.cn/mmbiz_png/two/640?wx_fmt=png",
            "https://mmbiz.qpic.cn/mmbiz_gif/three/640",
            "https://mmbiz.qpic.cn/mmbiz_jpg/four/640?wx_fmt=jpeg",
        ]
    );
    assert!(
        !urls.iter().any(|url| url.contains("placeholder")
            || url.contains("evil.example.com")
            || url.starts_with("data:")),
        "invalid or unreviewed images leaked into the media list"
    );
}

#[test]
fn uses_the_page_cover_when_the_body_has_no_reviewed_images() {
    let post = build(COVER_ONLY_FIXTURE, ARTICLE_URL, "AbCdEf123456").expect("cover-only fixture");
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.media_sources().count(), 1);
    let image = post.media_sources().next().expect("cover fallback image");
    assert_eq!(
        image.url.as_str(),
        "https://mmbiz.qpic.cn/mmbiz_jpg/cover-only/0?wx_fmt=jpeg"
    );
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some(image.url.as_str())
    );
}

#[test]
fn parses_text_only_article_without_images_as_rich_text() {
    let post = build(NO_IMAGE_FIXTURE, ARTICLE_URL, "AbCdEf123456")
        .expect("text-only article should resolve");
    assert_eq!(post.kind, ContentKind::RichText);
    assert_eq!(post.title.as_deref(), Some("沒有圖片的文章"));
    assert_eq!(post.content.as_deref(), Some("只有文字。"));
    assert!(post.media.is_empty());
}

#[test]
fn parses_cgi_data_image_note_and_pure_text_messages() {
    let image_note_html = r#"
        <html><body><script>
        window.cgiDataNew = {
            item_show_type: '8' * 1,
            title: '小綠書圖文',
            content_noencode: '第一行<br/>第二行',
            picture_page_info_list: [
                {
                    cdn_url: 'https://mmbiz.qpic.cn/mmbiz_jpg/fallback/0?wx_fmt=jpeg',
                    watermark_info: {
                        cdn_url: 'https://mmbiz.qpic.cn/mmbiz_jpg/origin/0?wx_fmt=jpeg',
                    },
                },
                {
                    cdn_url: 'https://mmbiz.qpic.cn/mmbiz_png/second/0?wx_fmt=png',
                },
            ],
        };
        </script></body></html>
    "#;
    let post = build(image_note_html, ARTICLE_URL, "ImgNote1").expect("image note");
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.title.as_deref(), Some("小綠書圖文"));
    assert_eq!(post.content.as_deref(), Some("第一行\n第二行"));
    let urls = post
        .media_sources()
        .map(|s| s.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://mmbiz.qpic.cn/mmbiz_jpg/origin/0?wx_fmt=jpeg",
            "https://mmbiz.qpic.cn/mmbiz_png/second/0?wx_fmt=png",
        ]
    );

    let text_msg_html = r#"
        <html><body><script>
        window.cgiDataNew = {
            item_show_type: '10' * 1,
            text_page_info: {
                content_noencode: '純文字消息&amp;測試<br>第二段',
            },
        };
        </script></body></html>
    "#;
    let post = build(text_msg_html, ARTICLE_URL, "TextMsg1").expect("pure text message");
    assert_eq!(post.kind, ContentKind::Text);
    assert_eq!(post.content.as_deref(), Some("純文字消息&測試\n第二段"));
    assert!(post.media.is_empty());
}

#[test]
fn returns_upstream_changed_when_the_content_container_is_missing() {
    let error = build(MISSING_CONTAINER_FIXTURE, ARTICLE_URL, "AbCdEf123456")
        .expect_err("missing container should be an upstream change");
    assert!(matches!(error, Error::UpstreamChanged));
}

#[test]
fn maps_deleted_and_rate_limited_pages() {
    let deleted = build(DELETED_FIXTURE, ARTICLE_URL, "AbCdEf123456")
        .expect_err("deleted article should not resolve");
    assert!(matches!(deleted, Error::NotFound));

    let limited = build(RATE_LIMITED_FIXTURE, ARTICLE_URL, "AbCdEf123456")
        .expect_err("rate-limited page should not resolve");
    assert!(matches!(limited, Error::RateLimited));
}

#[test]
fn maps_upstream_notices_when_the_content_container_is_empty() {
    // An empty `#js_content` next to a removal notice is a removed article,
    // not an article without media.
    let deleted = build(DELETED_EMPTY_CONTAINER_FIXTURE, ARTICLE_URL, "AbCdEf123456")
        .expect_err("a deleted page with an empty container should not resolve");
    assert!(matches!(deleted, Error::NotFound), "{deleted:?}");
}

#[test]
fn rejects_deeply_nested_article_markup_before_markdown_conversion() {
    let html = format!(
        "<html><body><div id=\"js_content\">{}{}</div></body></html>",
        "<div>".repeat(200),
        "</div>".repeat(200)
    );
    let error = build(&html, ARTICLE_URL, "AbCdEf123456")
        .expect_err("deeply nested container must be rejected");
    assert!(matches!(error, Error::UpstreamChanged), "{error:?}");

    // The notice below is a verbatim upstream string.
    let rate_limited = r#"
        <html><body>
          <p class="weui-msg__desc">当前环境异常，完成验证后即可继续访问。</p>
          <div id="js_content"></div>
        </body></html>
    "#;
    let limited = build(rate_limited, ARTICLE_URL, "AbCdEf123456")
        .expect_err("a rate-limited page with an empty container should not resolve");
    assert!(matches!(limited, Error::RateLimited), "{limited:?}");
}

#[test]
fn falls_back_to_og_title_when_activity_name_is_absent() {
    let post = build(OG_TITLE_FIXTURE, ARTICLE_URL, "AbCdEf123456").expect("og:title fixture");
    assert_eq!(post.title.as_deref(), Some("來自 og:title 的標題"));
    assert_eq!(post.media_sources().count(), 1);
}

#[test]
fn does_not_treat_article_body_text_as_a_blocked_page() {
    // The quoted notice is a verbatim upstream string; the surrounding sample
    // text is synthetic.
    let html = r#"
        <html><body>
          <h1 id="activity-name">讨论内容删除规则的正常文章</h1>
          <div id="js_content">
            <p>本文討論「该内容已被发布者删除」這一提示的含義。</p>
            <img data-src="https://mmbiz.qpic.cn/mmbiz_jpg/body/640?wx_fmt=jpeg">
          </div>
        </body></html>
    "#;
    let post = build(html, ARTICLE_URL, "AbCdEf123456")
        .expect("article body text must not be classified as a blocked page");
    assert_eq!(post.media_sources().count(), 1);
}
