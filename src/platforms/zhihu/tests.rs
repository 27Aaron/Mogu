use serde_json::Value;
use url::Url;

use crate::{ContentKind, CredentialStatus, Error, MediaItem, PlatformId};

use super::{
    ZhihuResolver, extract_share_url,
    parse::{extract_daily_origin_url, parse_pin, parse_qa_answer, parse_zhuanlan},
    sign::{sign_x_zse_96, sign_x_zse_96_with_iv},
};

const QA_ANSWER_FIXTURE: &str = include_str!("../../../tests/fixtures/zhihu/qa_answer.json");
const ZHUANLAN_TEXT_FIXTURE: &str =
    include_str!("../../../tests/fixtures/zhihu/zhuanlan_text.json");
const PIN_MIXED_FIXTURE: &str = include_str!("../../../tests/fixtures/zhihu/pin_mixed.json");
const DAILY_STORY_FIXTURE: &str = include_str!("../../../tests/fixtures/zhihu/daily_story.html");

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

    let random_sig = sign_x_zse_96(&url, &[("include", "data[*].content")], "ABCD-1234");
    assert!(random_sig.starts_with("2.0_"));
    assert_eq!(random_sig.len(), 68);
}

#[test]
fn extracts_qa_zhuanlan_pin_and_daily_urls() {
    let qa =
        extract_share_url("https://www.zhihu.com/question/12345/answer/67890?utm_id=1").unwrap();
    assert_eq!(
        qa.as_str(),
        "https://www.zhihu.com/question/12345/answer/67890"
    );

    let zl = extract_share_url("https://zhuanlan.zhihu.com/p/555555?utm_psn=1").unwrap();
    assert_eq!(zl.as_str(), "https://zhuanlan.zhihu.com/p/555555");

    let pin = extract_share_url("https://www.zhihu.com/pin/99999999").unwrap();
    assert_eq!(pin.as_str(), "https://www.zhihu.com/pin/99999999");

    let daily = extract_share_url("https://daily.zhihu.com/story/9794807").unwrap();
    assert_eq!(daily.as_str(), "https://daily.zhihu.com/story/9794807");

    assert!(matches!(
        extract_share_url("https://www.zhihu.com/people/someone"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_qa_zhuanlan_pin_mixed_and_daily_story_fixtures() {
    let qa_url = Url::parse("https://www.zhihu.com/question/123/answer/456").unwrap();
    let qa_data: Value = serde_json::from_str(QA_ANSWER_FIXTURE).unwrap();
    let qa = parse_qa_answer(&qa_url, "456", &qa_data).unwrap();
    assert_eq!(qa.platform, PlatformId::Zhihu);
    assert_eq!(qa.kind, ContentKind::ImageSet);
    assert_eq!(qa.media.len(), 1);
    assert!(qa.content.as_deref().unwrap().contains("零成本抽象"));

    let zl_url = Url::parse("https://zhuanlan.zhihu.com/p/555").unwrap();
    let zl_data: Value = serde_json::from_str(ZHUANLAN_TEXT_FIXTURE).unwrap();
    let zl = parse_zhuanlan(&zl_url, "555", &zl_data).unwrap();
    assert_eq!(zl.kind, ContentKind::RichText);
    assert!(zl.media.is_empty());

    let pin_url = Url::parse("https://www.zhihu.com/pin/777").unwrap();
    let pin_data: Value = serde_json::from_str(PIN_MIXED_FIXTURE).unwrap();
    let pin = parse_pin(&pin_url, "777", &pin_data).unwrap();
    assert_eq!(pin.kind, ContentKind::Mixed);
    assert_eq!(pin.title.as_deref(), Some("想法標題"));
    assert_eq!(pin.media.len(), 2);
    assert!(matches!(pin.media[0], MediaItem::Image { .. }));
    assert!(matches!(pin.media[1], MediaItem::Video { .. }));

    let origin = extract_daily_origin_url(DAILY_STORY_FIXTURE).unwrap();
    assert_eq!(
        origin.as_str(),
        "https://www.zhihu.com/question/123456/answer/789012"
    );
}

#[test]
fn resolver_reports_credential_status_and_redacts_debug() {
    let resolver = ZhihuResolver::with_cookie("d_c0=secret_token_value").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    assert!(!format!("{resolver:?}").contains("secret_token_value"));
}

#[test]
fn deeply_nested_html_returns_typed_error_instead_of_stack_overflow() {
    let url = Url::parse("https://zhuanlan.zhihu.com/p/555").unwrap();
    let html = format!("{}x{}", "<div>".repeat(200), "</div>".repeat(200));
    let data = serde_json::json!({ "title": "deep", "content": html });
    assert!(matches!(
        parse_zhuanlan(&url, "555", &data),
        Err(Error::UpstreamChanged)
    ));
}
