use url::Url;

use crate::{ContentKind, Error, MediaSourceKind, PlatformId, media::ytdlp::parse_info_json};

use super::{extract_share_url, parse::build_post_from_ytdlp};

#[test]
fn extracts_supported_facebook_video_and_reel_urls() {
    let watch =
        extract_share_url("https://www.facebook.com/watch/?v=1234567890&utm_source=test").unwrap();
    assert_eq!(
        watch.as_str(),
        "https://www.facebook.com/watch/?v=1234567890"
    );

    let reel = extract_share_url("https://www.facebook.com/reel/987654321?fs=e").unwrap();
    assert_eq!(reel.as_str(), "https://www.facebook.com/reel/987654321");

    let share = extract_share_url("https://www.facebook.com/share/r/AbCdEf123/").unwrap();
    assert_eq!(share.path(), "/share/r/AbCdEf123/");

    let videos = extract_share_url("https://www.facebook.com/Meta/videos/1122334455/").unwrap();
    assert_eq!(videos.path(), "/Meta/videos/1122334455/");

    assert!(matches!(
        extract_share_url("https://www.facebook.com/Meta/posts/12345"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn maps_ytdlp_metadata_into_facebook_post_and_rejects_live() {
    let url = Url::parse("https://www.facebook.com/watch/?v=123456").unwrap();
    let sample = serde_json::json!({
        "id": "123456",
        "title": "FB Clip",
        "description": "Clip desc",
        "webpage_url": "https://www.facebook.com/watch/?v=123456",
        "thumbnail": "https://scontent.xx.fbcdn.net/v/thumb.jpg",
        "duration": 30,
        "width": 1280,
        "height": 720
    });
    let info = parse_info_json(&sample).unwrap();
    let post = build_post_from_ytdlp(&url, info).unwrap();
    assert_eq!(post.platform, PlatformId::Facebook);
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(post.post_id, "123456");
    let primary = post.primary_video().unwrap();
    assert_eq!(primary.provenance, MediaSourceKind::External);
    assert_eq!(primary.duration_secs, Some(30));

    let live = parse_info_json(&serde_json::json!({"id": "99", "is_live": true})).unwrap();
    assert!(matches!(
        build_post_from_ytdlp(&url, live),
        Err(Error::UnsupportedContent(_))
    ));
}
