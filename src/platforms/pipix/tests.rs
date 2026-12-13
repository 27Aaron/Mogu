use reqwest::StatusCode;
use url::Url;

use super::{
    parse::build_post,
    resolver::{item_identity, map_status, validate_redirect},
    share::{extract_share_url, landing_item_url, normalize_share_url},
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
const RAW_RENDER_DATA_FIXTURE: &str =
    include_str!("../../../tests/fixtures/pipix/raw_render_data.html");
const LANDING_FIXTURE: &str = include_str!("../../../tests/fixtures/pipix/landing.html");

const ITEM_URL: &str = "https://h5.pipix.com/ppx/item/7023007472809941285";
const SHORT_URL: &str = "https://h5.pipix.com/s/JjDhKfn";
/// The page a short link redirects to: client-rendered, no `RENDER_DATA`.
const LANDING_URL: &str = "https://h5.pipix.com/item/7023007472809941285";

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
fn accepts_pasted_landing_links_as_the_same_item() {
    // `/item/<id>` is where short links land. It is the same item as
    // `/ppx/item/<id>`, so both shapes normalize to the canonical item page.
    for raw in [
        "https://h5.pipix.com/item/7023007472809941285?app_id=1319&utm_source=copy",
        "h5.pipix.com/item/7023007472809941285/",
        "http://h5.pipix.com/item/7023007472809941285",
        "看看 h5.pipix.com/item/7023007472809941285。",
    ] {
        assert_eq!(
            extract_share_url(raw).expect(raw).as_str(),
            ITEM_URL,
            "{raw}"
        );
    }

    match normalize_share_url(&Url::parse(LANDING_URL).unwrap()).unwrap() {
        super::share::ShareTarget::Item {
            post_id,
            canonical_url,
        } => {
            assert_eq!(post_id, "7023007472809941285");
            assert_eq!(canonical_url.as_str(), ITEM_URL);
        }
        super::share::ShareTarget::Short { .. } => panic!("expected item target"),
    }
}

#[test]
fn short_link_landing_pages_resolve_to_the_server_rendered_item_page() {
    let landing = landing_item_url(
        &Url::parse("https://h5.pipix.com/item/7023007472809941285?app_id=1319#top").unwrap(),
    )
    .expect("landing page maps to its item page");
    assert_eq!(landing.as_str(), ITEM_URL);

    // Only the landing shape on the reviewed page host is swapped.
    for raw in [
        ITEM_URL,
        SHORT_URL,
        "https://h5.pipix.com/item/abc",
        "https://h5.pipix.com/item/",
        "https://h5.pipix.com/item/7023007472809941285/extra",
        "https://h5.pipix.com.evil.test/item/7023007472809941285",
        "http://h5.pipix.com/item/7023007472809941285",
    ] {
        assert!(
            landing_item_url(&Url::parse(raw).unwrap()).is_none(),
            "unexpected landing page: {raw}"
        );
    }

    // The landing page renders client-side and carries no payload, which is
    // why the resolver swaps it instead of parsing its body.
    let error = build(LANDING_FIXTURE, ITEM_URL, "7023007472809941285")
        .expect_err("landing page has no render data");
    assert!(matches!(error, Error::UpstreamChanged));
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
        "https://h5.pipix.com/ppx/item/abc",
        "https://h5.pipix.com/ppx/item/",
        "https://h5.pipix.com/ppx/item/7023007472809941285/extra",
        "https://h5.pipix.com/item/abc",
        "https://h5.pipix.com/item/",
        "https://h5.pipix.com/item/7023007472809941285/extra",
        "https://h5.pipix.com/s/",
        "https://h5.pipix.com/s/JjDhKfn/extra",
        "https://h5.pipix.com.evil.test/ppx/item/7023007472809941285",
        "https://h5.pipix.com.evil.test/item/7023007472809941285",
        "https://h5.pipix.com./ppx/item/7023007472809941285",
        "https://user@jandan.net/ppx/item/7023007472809941285",
        "https://h5.pipix.com:8443/ppx/item/7023007472809941285",
        "https://h5.pipix.com:8443/item/7023007472809941285",
        "ftp://h5.pipix.com/ppx/item/7023007472809941285",
        "ftp://h5.pipix.com/item/7023007472809941285",
        "https://h5.pipix.com/ppx/item/123456789012345678901",
        "https://h5.pipix.com/item/123456789012345678901",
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
    assert!(matches!(
        extract_share_url("https://www.example.com/item/7023007472809941285"),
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
    // One video item; its CDN mirrors are fallbacks, not separate items.
    assert_eq!(post.media.len(), 1);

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

/// `url_list` carries CDN mirrors of one file: the first reviewed mirror is
/// the primary source and the remaining ones are its fallbacks. Unreviewed and
/// duplicate entries are dropped without disturbing that order.
#[test]
fn keeps_every_reviewed_video_mirror_as_a_fallback() {
    let post = build(VIDEO_FIXTURE, ITEM_URL, "7023007472809941285").expect("video fixture");
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(post.media.len(), 1);

    let primary = post.require_primary_video().expect("video source");
    assert_eq!(
        primary.url.as_str(),
        "https://v3-cdn-tos.ppxvod.com/video/example.mp4?auth=1"
    );

    let fallbacks = post.video_fallbacks();
    assert_eq!(fallbacks.len(), 1, "the second mirror must be kept");
    assert_eq!(
        fallbacks[0].url.as_str(),
        "https://v26-cdn-tos.ppxvod.com/video/example.mp4"
    );
    assert_eq!(
        (fallbacks[0].width, fallbacks[0].height),
        (Some(1280), Some(720)),
        "mirrors are the same file"
    );
    assert_eq!(
        post.media_sources()
            .map(|source| source.url.as_str())
            .collect::<Vec<_>>(),
        [
            "https://v3-cdn-tos.ppxvod.com/video/example.mp4?auth=1",
            "https://v26-cdn-tos.ppxvod.com/video/example.mp4",
        ]
    );
}

#[test]
fn keeps_literal_percent_sequences_in_plain_json_render_data() {
    let post = build(RAW_RENDER_DATA_FIXTURE, ITEM_URL, "7023007472809941285")
        .expect("plain JSON fixture");
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(
        post.title.as_deref(),
        Some("URL 編碼範例：hello%20world%2Ftest")
    );
    assert_eq!(
        post.media_sources()
            .map(|source| source.url.as_str())
            .collect::<Vec<_>>(),
        ["https://p3-ppx.byteimg.com/img/raw.jpg"]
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

    // The landing hop itself must keep passing the same validation.
    let landing =
        validate_redirect(Url::parse("http://h5.pipix.com/item/7023007472809941285?s=x").unwrap())
            .expect("same-host landing redirect is upgraded");
    assert_eq!(
        landing.as_str(),
        "https://h5.pipix.com/item/7023007472809941285?s=x"
    );

    for raw in [
        "https://apps.apple.com/app/id1",
        "https://h5.pipix.com.evil.test/ppx/item/1",
        "https://h5.pipix.com.evil.test/item/1",
        "http://unreviewed.example.com/ppx/item/1",
        "http://unreviewed.example.com/item/1",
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
