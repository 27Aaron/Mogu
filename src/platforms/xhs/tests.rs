use crate::{ContentKind, CredentialStatus, Error, MediaItem, PlatformId};

use super::{
    XhsResolver, extract_share_url,
    parse::{
        clean_xhs_hashtags, extract_initial_state, parse_initial_state, watermark_free_image_url,
    },
    share::extract_note_id,
    sign::{generate_a1, generate_web_id},
};

const PC_LIVE_PHOTO_FIXTURE: &str = include_str!("../../../tests/fixtures/xhs/pc_live_photo.html");
const H5_VIDEO_FIXTURE: &str = include_str!("../../../tests/fixtures/xhs/h5_video.html");
const PC_MISSING_NOTE_FIXTURE: &str =
    include_str!("../../../tests/fixtures/xhs/pc_missing_note.html");

#[test]
fn extracts_xhs_explore_discovery_and_short_urls() {
    let url = extract_share_url(
        "看筆記 https://www.xiaohongshu.com/explore/6a8cd4e7000000001f007ddf?xsec_token=abc&xsec_source=pc_feed",
    )
    .unwrap();
    assert_eq!(
        extract_note_id(&url).as_deref(),
        Some("6a8cd4e7000000001f007ddf")
    );
    assert!(url.as_str().contains("xsec_token=abc"));

    let discovery =
        extract_share_url("https://www.xiaohongshu.com/discovery/item/6a8cd4e7000000001f007ddf")
            .unwrap();
    assert_eq!(
        extract_note_id(&discovery).as_deref(),
        Some("6a8cd4e7000000001f007ddf")
    );

    let short = extract_share_url("http://xhslink.com/a/AbCdEf123").unwrap();
    assert_eq!(short.as_str(), "https://xhslink.com/a/AbCdEf123");

    assert!(matches!(
        extract_share_url("https://www.xiaohongshu.com/explore"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn generates_guest_ids_and_normalizes_watermark_free_urls_and_tags() {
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
fn parses_pc_live_photo_and_h5_video_fixtures() {
    let pc_state = extract_initial_state(PC_LIVE_PHOTO_FIXTURE).unwrap();
    let post = parse_initial_state("6a8cd4e7000000001f007ddf", &pc_state).unwrap();
    assert_eq!(post.platform, PlatformId::Xhs);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(
        post.canonical_url.as_str(),
        "https://www.xiaohongshu.com/explore/6a8cd4e7000000001f007ddf"
    );
    assert_eq!(post.content.as_deref(), Some("正文 #美食"));
    assert_eq!(post.media.len(), 2);
    assert!(matches!(post.media[0], MediaItem::LivePhoto { .. }));
    assert!(matches!(post.media[1], MediaItem::Image { .. }));

    let h5_state = extract_initial_state(H5_VIDEO_FIXTURE).unwrap();
    let h5_video = parse_initial_state("6b07b75100000000250100dd", &h5_state).unwrap();
    assert_eq!(h5_video.kind, ContentKind::Video);
    assert_eq!(h5_video.primary_video().unwrap().duration_secs, Some(23));
    assert_eq!(h5_video.content.as_deref(), Some("行動端實拍 #旅行"));
}

#[test]
fn reports_login_required_when_note_detail_is_gated() {
    let missing_state = extract_initial_state(PC_MISSING_NOTE_FIXTURE).unwrap();
    assert!(matches!(
        parse_initial_state("6a8cd4e7000000001f007ddf", &missing_state),
        Err(Error::LoginRequired)
    ));
}

#[test]
fn resolver_reports_credential_status_and_redacts_debug() {
    let resolver = XhsResolver::with_cookie("a1=abc; web_session=secret123").unwrap();
    assert_eq!(resolver.credential_status(), CredentialStatus::Present);
    assert!(!format!("{resolver:?}").contains("secret123"));
}
