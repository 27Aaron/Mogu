use crate::{ContentKind, PlatformId};

use super::{
    extract_share_url,
    parse::{parse_graphql_post, parse_html_post},
    share::extract_photo_id,
};

#[test]
fn extracts_kuaishou_short_and_web_urls() {
    let short = extract_share_url("看看 https://v.kuaishou.com/abc123 這個影片").unwrap();
    assert_eq!(short.as_str(), "https://v.kuaishou.com/abc123");

    let web = extract_share_url("https://www.kuaishou.com/short-video/3xabcdef12345").unwrap();
    assert_eq!(extract_photo_id(&web).as_deref(), Some("3xabcdef12345"));
}

#[test]
fn parses_graphql_video_and_init_state_atlas() {
    let gql = serde_json::json!({
        "data": {
            "visionVideoDetail": {
                "photo": {
                    "id": "3xabc",
                    "caption": "快手測試影片",
                    "coverUrl": "https://p1.a.yximgs.com/cover.jpg",
                    "manifestH265": {
                        "adaptationSet": [{
                            "duration": 15000,
                            "representation": [{
                                "url": "https://v2.kwaicdn.com/ignored.mp4",
                                "backupUrl": ["https://txmov2.a.yximgs.com/video.mp4"],
                                "codecs": "hevc",
                                "width": 720,
                                "height": 1280
                            }]
                        }]
                    }
                }
            }
        }
    });
    let video = parse_graphql_post("3xabc", &gql).unwrap();
    assert_eq!(video.platform, PlatformId::Kuaishou);
    assert_eq!(video.kind, ContentKind::Video);
    assert_eq!(video.primary_video().unwrap().duration_secs, Some(15));

    let html = r#"<script>window.INIT_STATE = {"page":{"photo":{"caption":"快手圖集","ext_params":{"atlas":{"cdn":["p2.a.yximgs.com"],"list":["/ufile/atlas/1.webp","/ufile/atlas/2.webp"],"size":[{"w":1080,"h":1440},{"w":1080,"h":1440}]}}}}};</script>"#;
    let atlas = parse_html_post("3xatlas", html).unwrap();
    assert_eq!(atlas.kind, ContentKind::ImageSet);
    assert_eq!(atlas.media.len(), 2);
}
