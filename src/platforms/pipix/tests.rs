use reqwest::StatusCode;
use url::Url;

use super::{
    parse::build_post,
    resolver::{item_identity, map_status, validate_redirect},
    share::{extract_share_url, normalize_share_url},
};
use crate::{
    Error, PlatformId, Result,
    model::{ContentKind, ResolvedPost},
};

const VIDEO_FIXTURE: &str = include_str!("../../../tests/fixtures/pipix/video.html");
const IMAGE_FIXTURE: &str = include_str!("../../../tests/fixtures/pipix/image.html");
const NO_MEDIA_FIXTURE: &str = include_str!("../../../tests/fixtures/pipix/no_media.html");
const MISSING_ITEM_FIXTURE: &str = include_str!("../../../tests/fixtures/pipix/missing_item.html");
const MISSING_FIELDS_FIXTURE: &str =
    include_str!("../../../tests/fixtures/pipix/missing_fields.html");
const UNKNOWN_TYPE_FIXTURE: &str = include_str!("../../../tests/fixtures/pipix/unknown_type.html");
const VIDEO_UNREVIEWED_FIXTURE: &str =
    include_str!("../../../tests/fixtures/pipix/video_unreviewed.html");
const MISSING_RENDER_DATA_FIXTURE: &str =
    include_str!("../../../tests/fixtures/pipix/missing_render_data.html");

const ITEM_URL: &str = "https://h5.pipix.com/ppx/item/7023007472809941285";
const SHORT_URL: &str = "https://h5.pipix.com/s/JjDhKfn";

fn build(fixture: &str, raw: &str, post_id: &str) -> Result<ResolvedPost> {
    build_post(
        fixture,
        Url::parse(raw).expect("test URL must parse"),
        post_id.to_owned(),
    )
}

#[test]
fn extracts_short_links_and_item_pages() {
    let short =
        extract_share_url("看看 https://h5.pipix.com/s/JjDhKfn/。 謝謝").expect("short link");
    assert_eq!(short.as_str(), SHORT_URL);

    let item = extract_share_url(
        "https://h5.pipix.com/ppx/item/7023007472809941285?app_id=1319&utm_source=weixin#top",
    )
    .expect("item page");
    assert_eq!(item.as_str(), ITEM_URL);
}

#[test]
fn upgrades_http_and_strips_tracking_parameters() {
    assert_eq!(
        extract_share_url("http://h5.pipix.com/ppx/item/7023007472809941285?timestamp=1")
            .expect("http item")
            .as_str(),
        ITEM_URL
    );
    assert_eq!(
        extract_share_url("http://h5.pipix.com/s/JjDhKfn/?utm_source=copy")
            .expect("http short link")
            .as_str(),
        SHORT_URL
    );
}

#[test]
fn derives_numeric_item_id_and_rejects_unsafe_or_malformed_urls() {
    let normalized =
        normalize_share_url(&Url::parse("https://h5.pipix.com/ppx/item/000123456789").unwrap())
            .unwrap();
    match normalized {
        super::share::ShareTarget::Item {
            post_id,
            canonical_url,
        } => {
            assert_eq!(post_id, "123456789");
            assert_eq!(
                canonical_url.as_str(),
                "https://h5.pipix.com/ppx/item/123456789"
            );
        }
        super::share::ShareTarget::Short { .. } => panic!("expected item target"),
    }

    for raw in [
        "https://h5.pipix.com/item/7023007472809941285",
        "https://h5.pipix.com/ppx/item/abc",
        "https://h5.pipix.com/ppx/item/",
        "https://h5.pipix.com/ppx/item/7023007472809941285/extra",
        "https://h5.pipix.com/s/",
        "https://h5.pipix.com/s/JjDhKfn/extra",
        "https://h5.pipix.com.evil.test/ppx/item/7023007472809941285",
        "https://h5.pipix.com./ppx/item/7023007472809941285",
        "https://user@jandan.net/ppx/item/7023007472809941285",
        "https://h5.pipix.com:8443/ppx/item/7023007472809941285",
        "ftp://h5.pipix.com/ppx/item/7023007472809941285",
        "https://h5.pipix.com/ppx/item/123456789012345678901",
    ] {
        let url = Url::parse(raw).expect("test URL must parse");
        assert!(
            normalize_share_url(&url).is_err(),
            "expected rejection for {raw}"
        );
    }
    assert!(matches!(
        extract_share_url("https://www.example.com/ppx/item/7023007472809941285"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_image_sets_with_ordered_deduplicated_protocol_relative_urls() {
    let post = build(IMAGE_FIXTURE, ITEM_URL, "7023007472809941285").expect("image fixture");
    assert_eq!(post.platform, PlatformId::Pipix);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.title.as_deref(), Some("示例圖文貼文"));
    assert!(post.content.is_none());

    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://p3-ppx.byteimg.com/img/one.jpg",
            "https://p9-ppx-sign.byteimg.com/img/two.jpg?sign=1",
            "https://p3.pstatp.com/img/four.jpg",
        ]
    );
    assert_eq!(post.cover_url.as_ref().map(Url::as_str), Some(urls[0]));
}

#[test]
fn parses_video_with_cover_dimensions_and_https_upgrade() {
    let post = build(VIDEO_FIXTURE, ITEM_URL, "7023007472809941285").expect("video fixture");
    assert_eq!(post.platform, PlatformId::Pipix);
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(post.title.as_deref(), Some("示例影片貼文"));
    assert_eq!(post.media_sources().count(), 1);

    let video = post.require_primary_video().expect("video source");
    assert_eq!(
        video.url.as_str(),
        "https://v3-cdn-tos.ppxvod.com/video/example.mp4?auth=1"
    );
    assert_eq!((video.width, video.height), (Some(1280), Some(720)));
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://p9-ppx-sign.byteimg.com/cover.jpg?sign=1")
    );
}

#[test]
fn returns_media_unavailable_when_no_reviewed_media_exists() {
    for fixture in [NO_MEDIA_FIXTURE, VIDEO_UNREVIEWED_FIXTURE] {
        let error = build(fixture, ITEM_URL, "7023007472809941285").expect_err("no reviewed media");
        assert!(matches!(error, Error::MediaUnavailable));
    }
}

#[test]
fn returns_upstream_changed_for_missing_or_unknown_payload_fields() {
    for fixture in [
        MISSING_RENDER_DATA_FIXTURE,
        MISSING_ITEM_FIXTURE,
        MISSING_FIELDS_FIXTURE,
        UNKNOWN_TYPE_FIXTURE,
    ] {
        let error = build(fixture, ITEM_URL, "7023007472809941285")
            .expect_err("malformed payload must be an upstream change");
        assert!(matches!(error, Error::UpstreamChanged));
    }
}

#[test]
fn redirects_stay_on_pipix_and_final_pages_must_be_item_pages() {
    let item = Url::parse(ITEM_URL).unwrap();
    assert_eq!(
        item_identity(&item).map(|(id, url)| (id, url.as_str().to_owned())),
        Some(("7023007472809941285".to_owned(), ITEM_URL.to_owned()))
    );
    assert!(item_identity(&Url::parse(SHORT_URL).unwrap()).is_none());

    let upgraded = validate_redirect(Url::parse("http://h5.pipix.com/s/code").unwrap())
        .expect("same-host HTTP redirect is upgraded");
    assert_eq!(upgraded.as_str(), "https://h5.pipix.com/s/code");

    for raw in [
        "https://apps.apple.com/app/id1",
        "https://h5.pipix.com.evil.test/ppx/item/1",
        "http://unreviewed.example.com/ppx/item/1",
    ] {
        assert!(
            validate_redirect(Url::parse(raw).unwrap()).is_err(),
            "expected redirect rejection for {raw}"
        );
    }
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
