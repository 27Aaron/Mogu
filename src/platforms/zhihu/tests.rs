use url::Url;

use crate::{ContentKind, CredentialStatus, PlatformId};

use super::{
    ZhihuResolver, extract_share_url,
    parse::{extract_daily_origin_url, parse_pin, parse_qa_answer, parse_zhuanlan},
    sign::sign_x_zse_96_with_iv,
};

#[test]
fn x_zse_96_matches_golden_vector_bit_for_bit() {
    let url = Url::parse("https://www.zhihu.com/api/v4/answers/123456").unwrap();
    let iv: [u8; 16] = std::array::from_fn(|i| i as u8);
    let sig = sign_x_zse_96_with_iv(
        &url,
        &[("include", "data[*].content")],
        "ABCD-1234",
        "",
        None,
        iv,
    );
    assert_eq!(
        sig,
        "2.0_rgb/g1IqLT5wpD5a70cS35rNy9WnRg6A7+xTrk7YS=Vjnd6LtWxp8dmfqxxnpR66"
    );
}

#[test]
fn extracts_qa_zhuanlan_pin_and_daily_urls() {
    let qa =
        extract_share_url("https://www.zhihu.com/question/12345/answer/67890?utm_id=1").unwrap();
    assert_eq!(
        qa.as_str(),
        "https://www.zhihu.com/question/12345/answer/67890"
    );

    let zl = extract_share_url("https://zhuanlan.zhihu.com/p/555555").unwrap();
    assert_eq!(zl.as_str(), "https://zhuanlan.zhihu.com/p/555555");

    let pin = extract_share_url("https://www.zhihu.com/pin/99999999").unwrap();
    assert_eq!(pin.as_str(), "https://www.zhihu.com/pin/99999999");

    let daily = extract_share_url("https://daily.zhihu.com/story/9777777").unwrap();
    assert_eq!(daily.as_str(), "https://daily.zhihu.com/story/9777777");
}

#[test]
fn parses_qa_zhuanlan_pin_and_daily_origin_link() {
    let url = Url::parse("https://www.zhihu.com/question/123/answer/456").unwrap();
    let qa_data = serde_json::json!({
        "question": {"title": "為什麼 Rust 很快？"},
        "content": "<p>零成本抽象</p><img src=\"https://picx.zhimg.com/v2-abc.jpg\" /><img src=\"data:image/svg+xml;base64,xxx\" />"
    });
    let qa = parse_qa_answer(&url, "456", &qa_data).unwrap();
    assert_eq!(qa.platform, PlatformId::Zhihu);
    assert_eq!(qa.kind, ContentKind::ImageSet);
    assert_eq!(qa.media.len(), 1);
    assert!(qa.content.as_deref().unwrap().contains("零成本抽象"));

    let zl_url = Url::parse("https://zhuanlan.zhihu.com/p/555").unwrap();
    let zl = parse_zhuanlan(
        &zl_url,
        "555",
        &serde_json::json!({"title": "專欄", "content": "<p>純文字專欄</p>"}),
    )
    .unwrap();
    assert_eq!(zl.kind, ContentKind::RichText);

    let pin_url = Url::parse("https://www.zhihu.com/pin/777").unwrap();
    let pin = parse_pin(
        &pin_url,
        "777",
        &serde_json::json!({
            "content": [
                {"type": "text", "title": "", "content": "想法文字"},
                {"type": "image", "original_url": "https://pic1.zhimg.com/orig.jpg", "url": "https://pic1.zhimg.com/thumb.jpg", "width": 1000, "height": 800}
            ]
        }),
    )
    .unwrap();
    assert_eq!(pin.kind, ContentKind::ImageSet);
    assert_eq!(pin.content.as_deref(), Some("想法文字"));

    let origin = extract_daily_origin_url(
        r#"<div><a href="https://www.zhihu.com/question/1/answer/2">查看知乎原文</a></div>"#,
    )
    .unwrap();
    assert_eq!(origin.as_str(), "https://www.zhihu.com/question/1/answer/2");

    let resolver = ZhihuResolver::with_cookie("d_c0=secret_token_value").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    assert!(!format!("{resolver:?}").contains("secret_token_value"));
}
