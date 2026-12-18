use reqwest::StatusCode;
use url::Url;

use super::{
    parse::{build_post, map_error_code},
    resolver::map_status,
    share::{extract_share_url, normalize_share_url},
};
use crate::{
    Error, PlatformId, Result,
    model::{ContentKind, ResolvedPost},
};

const IMAGE_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/tieba/image_thread.json");
const VIDEO_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/tieba/video_thread.json");
const TEXT_ONLY_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/tieba/text_only.json");
const NOT_FOUND_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/tieba/not_found.json");
const DELETED_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/tieba/deleted_legacy.json");
const RATE_LIMITED_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/tieba/rate_limited.json");
const MISSING_STRUCTURE_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/tieba/missing_structure.json");
const BAD_VIDEO_FALLBACK_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/tieba/bad_video_fallback.json");
const NULL_MEDIA_VIDEO_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/tieba/null_media_video.json");
const NULL_MEDIA_TEXT_ONLY_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/tieba/null_media_text_only.json");

const THREAD_URL: &str = "https://tieba.baidu.com/p/9939510114";

fn build(fixture: &[u8], raw: &str, post_id: &str) -> Result<ResolvedPost> {
    build_post(
        fixture,
        Url::parse(raw).expect("test URL must parse"),
        post_id.to_owned(),
    )
}

#[test]
fn extracts_thread_urls_and_strips_pagination() {
    let url = extract_share_url(
        "看看這個 https://tieba.baidu.com/p/9939510114?pn=2&see_lz=1#comment。 謝謝",
    )
    .expect("thread URL");
    assert_eq!(url.as_str(), THREAD_URL);
}

#[test]
fn upgrades_http_and_normalizes_www_and_schemeless_links() {
    for raw in [
        "http://tieba.baidu.com/p/9939510114?pn=3",
        "https://www.tieba.baidu.com/p/9939510114",
        "tieba.baidu.com/p/9939510114",
    ] {
        assert_eq!(
            extract_share_url(raw).expect(raw).as_str(),
            THREAD_URL,
            "{raw}"
        );
    }
}

#[test]
fn derives_numeric_thread_id_and_rejects_unsafe_or_malformed_urls() {
    let normalized =
        normalize_share_url(&Url::parse("https://tieba.baidu.com/p/0009939510114").unwrap())
            .unwrap();
    assert_eq!(normalized.post_id, "9939510114");
    assert_eq!(normalized.canonical_url.as_str(), THREAD_URL);

    for raw in [
        "https://tieba.baidu.com/p/abc",
        "https://tieba.baidu.com/p/",
        "https://tieba.baidu.com/f?kw=tieba",
        "https://tieba.baidu.com/p/9939510114/extra",
        "https://tieba.baidu.com.evil.test/p/9939510114",
        "https://tieba.baidu.com./p/9939510114",
        "https://user@jandan.net/p/9939510114",
        "https://tieba.baidu.com:8443/p/9939510114",
        "ftp://tieba.baidu.com/p/9939510114",
        "https://tieba.baidu.com/p/123456789012345678901",
    ] {
        let url = Url::parse(raw).expect("test URL must parse");
        assert!(
            normalize_share_url(&url).is_err(),
            "expected rejection for {raw}"
        );
    }
    assert!(matches!(
        extract_share_url("https://www.example.com/p/9939510114"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_ordered_deduplicated_images_with_metadata() {
    let post = build(IMAGE_FIXTURE, THREAD_URL, "9939510114").expect("image fixture");
    assert_eq!(post.platform, PlatformId::Tieba);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.title.as_deref(), Some("示例圖文貼文"));
    assert_eq!(post.content.as_deref(), Some("第一段正文。\n第二段正文。"));

    let images = post.media_sources().collect::<Vec<_>>();
    let urls = images
        .iter()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://imgsrc.baidu.com/forum/pic/item/one.jpg",
            "https://tiebapic.baidu.com/forum/pic/item/two.png?tbpicau=1",
            "https://hiphotos.baidu.com/forum/pic/item/three.jpg",
            "https://imgsrc.baidu.com/forum/pic/item/four.jpg",
        ]
    );
    assert_eq!((images[0].width, images[0].height), (Some(480), Some(800)));
    assert_eq!((images[1].width, images[1].height), (Some(560), Some(470)));
    assert_eq!((images[3].width, images[3].height), (Some(300), Some(200)));
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://imgsrc.baidu.com/forum/pic/item/one.jpg")
    );
}

#[test]
fn video_takes_precedence_over_attached_images() {
    let post = build(VIDEO_FIXTURE, THREAD_URL, "9939510114").expect("video fixture");
    assert_eq!(post.platform, PlatformId::Tieba);
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(post.title.as_deref(), Some("示例影片貼文"));
    assert_eq!(post.content.as_deref(), Some("影片正文。"));
    assert_eq!(post.media_sources().count(), 1);

    let video = post.require_primary_video().expect("video source");
    assert_eq!(
        video.url.as_str(),
        "https://tb-video.bdstatic.com/tieba-video/example.mp4?auth=1"
    );
    assert_eq!((video.width, video.height), (Some(720), Some(1280)));
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://tiebapic.baidu.com/forum/thumb/example.jpg?tbpicau=1")
    );
}

#[test]
fn falls_back_to_images_when_the_video_url_is_unreviewed() {
    let post = build(BAD_VIDEO_FALLBACK_FIXTURE, THREAD_URL, "9939510114")
        .expect("bad video fallback fixture");
    assert_eq!(post.kind, ContentKind::ImageSet);
    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        ["https://tiebapic.baidu.com/forum/pic/item/fallback.jpg"]
    );
}

#[test]
fn parses_text_only_threads_as_text_posts() {
    let post = build(TEXT_ONLY_FIXTURE, THREAD_URL, "9939510114")
        .expect("text-only thread should resolve");
    assert_eq!(post.kind, ContentKind::Text);
    assert!(post.media.is_empty());
    assert_eq!(post.title.as_deref(), Some("只有文字的貼文"));
}

#[test]
fn explicit_null_arrays_behave_like_empty_ones() {
    let post = build(NULL_MEDIA_VIDEO_FIXTURE, THREAD_URL, "9939510114").expect("null media");
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(post.title.as_deref(), Some("媒體欄位為空值"));
    assert!(post.content.is_none(), "null content has no text");
    assert_eq!(post.media_sources().count(), 1);

    // A null `media` list is simply "no images", resolving as a text-only post.
    let null_post = build(NULL_MEDIA_TEXT_ONLY_FIXTURE, THREAD_URL, "9939510114")
        .expect("null-media text-only thread should resolve");
    assert_eq!(null_post.kind, ContentKind::Text);
    assert!(null_post.media.is_empty());
    let text_post = build(TEXT_ONLY_FIXTURE, THREAD_URL, "9939510114")
        .expect("text-only thread should resolve");
    assert_eq!(text_post.kind, ContentKind::Text);
}

#[test]
fn maps_api_and_http_errors() {
    for fixture in [NOT_FOUND_FIXTURE, DELETED_FIXTURE] {
        let error =
            build(fixture, THREAD_URL, "9939510114").expect_err("deleted thread must not resolve");
        assert!(matches!(error, Error::NotFound));
    }
    let error = build(RATE_LIMITED_FIXTURE, THREAD_URL, "9939510114")
        .expect_err("rate-limited thread must not resolve");
    assert!(matches!(error, Error::RateLimited));

    let error = build(MISSING_STRUCTURE_FIXTURE, THREAD_URL, "9939510114")
        .expect_err("missing thread structure must be an upstream change");
    assert!(matches!(error, Error::UpstreamChanged));

    assert!(matches!(map_error_code(4), Error::NotFound));
    assert!(matches!(map_error_code(220_034), Error::RateLimited));
    assert!(matches!(map_error_code(999_999), Error::UpstreamChanged));
}

#[test]
fn maps_upstream_statuses() {
    assert!(map_status(StatusCode::OK).is_ok());
    assert!(matches!(
        map_status(StatusCode::NOT_FOUND),
        Err(Error::NotFound)
    ));
    assert!(matches!(map_status(StatusCode::GONE), Err(Error::NotFound)));
    assert!(matches!(
        map_status(StatusCode::FORBIDDEN),
        Err(Error::RateLimited)
    ));
    assert!(matches!(
        map_status(StatusCode::TOO_MANY_REQUESTS),
        Err(Error::RateLimited)
    ));
    assert!(matches!(
        map_status(StatusCode::FOUND),
        Err(Error::UpstreamChanged)
    ));
    assert!(matches!(
        map_status(StatusCode::INTERNAL_SERVER_ERROR),
        Err(Error::Network(_))
    ));
}
