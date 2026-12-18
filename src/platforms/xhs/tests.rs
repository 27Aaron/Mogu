use crate::{ContentKind, CredentialStatus, MediaItem, PlatformId};

use super::{
    XhsResolver, extract_share_url,
    parse::{
        clean_xhs_hashtags, extract_initial_state, parse_initial_state, watermark_free_image_url,
    },
    share::extract_note_id,
    sign::{generate_a1, generate_web_id},
};

#[test]
fn extracts_xhs_urls_and_generates_valid_guest_ids() {
    let url = extract_share_url(
        "看筆記 https://www.xiaohongshu.com/explore/65a1b2c3000000001e023456?xsec_token=abc&xsec_source=pc_feed",
    )
    .unwrap();
    assert_eq!(
        extract_note_id(&url).as_deref(),
        Some("65a1b2c3000000001e023456")
    );
    assert!(url.as_str().contains("xsec_token=abc"));

    let short = extract_share_url("https://xhslink.com/o/AbCdEf123").unwrap();
    assert_eq!(short.host_str(), Some("xhslink.com"));

    let a1 = generate_a1();
    assert_eq!(a1.len(), 52);
    let web_id = generate_web_id(&a1);
    assert_eq!(web_id.len(), 32);

    assert_eq!(
        watermark_free_image_url(
            "https://sns-webpic-qc.xhscdn.com/20260101/0123456789abcdef0123456789abcdef/1040g0083123456!nd_dft_wlteh_jpg_3"
        ),
        "https://sns-img-hw.xhscdn.com/1040g0083123456?imageView2/format/jpg"
    );
    assert_eq!(
        clean_xhs_hashtags("好看 #旅行[话题]# 分享"),
        "好看 #旅行 分享"
    );
}

#[test]
fn parses_pc_live_photo_and_h5_video_initial_state() {
    let html = r#"<html><script>window.__INITIAL_STATE__={"note":{"firstNoteId":"65a1b2c3000000001e023456","noteDetailMap":{"65a1b2c3000000001e023456":{"note":{"title":"實況筆記","desc":"正文 #美食[话题]#","type":"normal","extra":undefined,"imageList":[{"urlDefault":"https://sns-webpic-qc.xhscdn.com/20260101/0123456789abcdef0123456789abcdef/img1!nd_dft","width":1080,"height":1440,"livePhoto":true,"stream":{"h264":[{"masterUrl":"https://sns-video-bd.xhscdn.com/live1.mp4"}]}},{"urlDefault":"https://sns-webpic-qc.xhscdn.com/20260101/0123456789abcdef0123456789abcdef/img2!nd_dft","width":1080,"height":1440,"livePhoto":false}]}}}}};</script></html>"#;
    let state = extract_initial_state(html).unwrap();
    let post = parse_initial_state("65a1b2c3000000001e023456", &state).unwrap();
    assert_eq!(post.platform, PlatformId::Xhs);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(
        post.canonical_url.as_str(),
        "https://www.xiaohongshu.com/explore/65a1b2c3000000001e023456"
    );
    assert_eq!(post.content.as_deref(), Some("正文 #美食"));
    assert_eq!(post.media.len(), 2);
    assert!(matches!(post.media[0], MediaItem::LivePhoto { .. }));
    assert!(matches!(post.media[1], MediaItem::Image { .. }));

    let resolver = XhsResolver::with_cookie("a1=abc; web_session=secret123").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    assert!(!format!("{resolver:?}").contains("secret123"));
}
