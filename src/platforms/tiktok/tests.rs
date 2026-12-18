use crate::{ContentKind, Error, PlatformId};

use super::{
    extract_share_url,
    parse::{build_post_from_universal, extract_universal_data},
    share::extract_item_id,
};

#[test]
fn extracts_tiktok_video_photo_and_short_urls() {
    let video = extract_share_url(
        "https://www.tiktok.com/@user/video/7312345678901234567?is_from_webapp=1",
    )
    .unwrap();
    assert_eq!(
        extract_item_id(&video).as_deref(),
        Some("7312345678901234567")
    );

    let short = extract_share_url("https://vt.tiktok.com/ZSNabcdef/").unwrap();
    assert_eq!(short.host_str(), Some("vt.tiktok.com"));

    assert!(matches!(
        extract_share_url("https://www.tiktok.com/share/user/123"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_universal_rehydration_video_and_photo_slideshow() {
    let video_html = r#"<html><script id="__UNIVERSAL_DATA_FOR_REHYDRATION__">{"__DEFAULT_SCOPE__":{"webapp.video-detail":{"statusCode":0,"itemInfo":{"itemStruct":{"desc":"TikTok clip","video":{"duration":18,"width":720,"height":1280,"originCover":"https://p16-sign.tiktokcdn.com/cover.jpg","bitrateInfo":[{"Bitrate":1200000,"PlayAddr":{"Width":1080,"Height":1920,"DataSize":"2400000","UrlList":["https://v16-webapp.tiktokcdn.com/hd.mp4"]}}]}}}}}}</script></html>"#;
    let scope = extract_universal_data(video_html).unwrap();
    let post = build_post_from_universal("7312345678901234567", &scope).unwrap();
    assert_eq!(post.platform, PlatformId::Tiktok);
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(post.primary_video().unwrap().width, Some(1080));
    assert_eq!(post.primary_video().unwrap().duration_secs, Some(18));

    let photo_scope = serde_json::json!({
        "webapp.video-detail": {
            "statusCode": 0,
            "itemInfo": {
                "itemStruct": {
                    "desc": "Slideshow",
                    "imagePost": {
                        "images": [
                            {"imageWidth": 1080, "imageHeight": 1440, "imageURL": {"urlList": ["https://p16.tiktokcdn.com/slide1.jpg"]}},
                            {"imageWidth": 1080, "imageHeight": 1440, "imageURL": {"urlList": ["https://p16.tiktokcdn.com/slide2.jpg"]}}
                        ]
                    }
                }
            }
        }
    });
    let photo_post = build_post_from_universal("7312345678901234568", &photo_scope).unwrap();
    assert_eq!(photo_post.kind, ContentKind::ImageSet);
    assert_eq!(photo_post.media.len(), 2);
}
