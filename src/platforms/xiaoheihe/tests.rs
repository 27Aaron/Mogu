use serde_json::Value;

use crate::{ContentKind, Error, MediaItem, PlatformId};

use super::{
    extract_share_url,
    parse::{original_image_url, parse_link_tree},
    share::extract_link_id,
    sign::{compute_hkey, des_ecb_obfuscate, encrypt_shumei_uid, sign_hkey},
};

const LINK_VIDEO_FIXTURE: &str = include_str!("../../../tests/fixtures/xiaoheihe/link_video.json");
const LINK_MIXED_FIXTURE: &str = include_str!("../../../tests/fixtures/xiaoheihe/link_mixed.json");
const LINK_TEXT_FIXTURE: &str =
    include_str!("../../../tests/fixtures/xiaoheihe/link_text_only.json");

#[test]
fn hkey_matches_golden_vector_bit_for_bit() {
    let hkey = compute_hkey(
        "/bbs/app/link/tree",
        1_700_000_001,
        "0123456789ABCDEF0123456789ABCDEF",
    );
    assert_eq!(hkey, "YT27P47");

    let params = sign_hkey("/bbs/app/link/tree");
    assert_eq!(params.hkey.len(), 7);
    assert_eq!(params.nonce.len(), 32);
}

#[test]
fn des_ecb_obfuscate_matches_golden_vectors_bit_for_bit() {
    assert_eq!(
        des_ecb_obfuscate("heybox_website", "uy7mzc4h").unwrap(),
        "2jpTW+3W6P//jTYLqlf0KA=="
    );
    assert_eq!(
        des_ecb_obfuscate("12345678", "uy7mzc4h").unwrap(),
        "NniIdMKAQUy8gmN9jFWuXg=="
    );
    assert_eq!(des_ecb_obfuscate("", "uy7mzc4h").unwrap(), "vIJjfYxVrl4=");
}

#[test]
fn shumei_rsa_public_key_decodes_and_encrypts_uid() {
    let first = encrypt_shumei_uid("550e8400-e29b-41d4-a716-446655440000").unwrap();
    let second = encrypt_shumei_uid("550e8400-e29b-41d4-a716-446655440000").unwrap();
    assert_eq!(first.len(), 128);
    assert_eq!(second.len(), 128);
    assert_ne!(first, second);
}

#[test]
fn extracts_xiaoheihe_urls_and_recovers_original_images() {
    let url =
        extract_share_url("https://api.xiaoheihe.cn/v3/bbs/app/api/web/share?link_id=199979149")
            .unwrap();
    assert_eq!(extract_link_id(&url).as_deref(), Some("199979149"));

    let direct = extract_share_url("https://www.xiaoheihe.cn/app/bbs/link/199979149").unwrap();
    assert_eq!(extract_link_id(&direct).as_deref(), Some("199979149"));

    assert_eq!(
        original_image_url("https://imgheybox.max-c.com/bbs/2026/a/thumb.jpg?x-oss=1"),
        "https://imgheybox.max-c.com/bbs/2026/a.jpg"
    );

    assert!(matches!(
        extract_share_url("https://www.xiaoheihe.cn/app/bbs/home"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_video_mixed_gif_and_text_only_fixtures() {
    let video_res: Value = serde_json::from_str(LINK_VIDEO_FIXTURE).unwrap();
    let video = parse_link_tree("199979149", &video_res).unwrap();
    assert_eq!(video.platform, PlatformId::Xiaoheihe);
    assert_eq!(video.kind, ContentKind::Video);
    assert_eq!(video.title.as_deref(), Some("小黑盒測試影片"));

    let mixed_res: Value = serde_json::from_str(LINK_MIXED_FIXTURE).unwrap();
    let mixed = parse_link_tree("199979150", &mixed_res).unwrap();
    assert_eq!(mixed.kind, ContentKind::Mixed);
    assert!(matches!(mixed.media[0], MediaItem::Image { .. }));
    assert!(matches!(mixed.media[1], MediaItem::Animation { .. }));
    assert_eq!(
        mixed.media_sources().next().unwrap().url.as_str(),
        "https://imgheybox.max-c.com/p/1.jpg"
    );

    let text_res: Value = serde_json::from_str(LINK_TEXT_FIXTURE).unwrap();
    let text = parse_link_tree("199979151", &text_res).unwrap();
    assert_eq!(text.kind, ContentKind::RichText);
    assert!(text.media.is_empty());
    assert_eq!(text.content.as_deref(), Some("只有正文沒有圖片"));
}
