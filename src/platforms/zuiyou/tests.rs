use reqwest::StatusCode;
use url::Url;

use super::{
    parse::build_post,
    resolver::{map_status, validate_redirect},
    share::{ShareTarget, extract_share_url, normalize_share_url},
};
use crate::{
    Error, PlatformId, Result,
    model::{ContentKind, MediaItem, ResolvedPost},
};

const MIXED_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/zuiyou/mixed.json");
const IMAGE_ONLY_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/zuiyou/image_only.json");
const VIDEO_ONLY_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/zuiyou/video_only.json");
const MISSING_URLS_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/zuiyou/missing_urls.json");
const MISSING_VIDEO_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/zuiyou/missing_video.json");
const UNREVIEWED_ONLY_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/zuiyou/unreviewed_only.json");
const EMPTY_POST_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/zuiyou/empty_post.json");
const NO_MEDIA_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/zuiyou/no_media.json");
const MISSING_POST_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/zuiyou/missing_post.json");
const MISSING_POST_OTHER_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/zuiyou/missing_post_other.json");

const SHARE_URL: &str = "https://share.xiaochuankeji.cn/hybrid/share/post?pid=423835942";
const SHORT_URL: &str = "https://s.izuiyou.com/s/AbC_-123";

fn build(fixture: &[u8], raw: &str, pid: &str) -> Result<ResolvedPost> {
    build_post(
        fixture,
        Url::parse(raw).expect("test URL must parse"),
        pid.to_owned(),
    )
}

#[test]
fn extracts_share_pages_and_short_links() {
    let share = extract_share_url(
        "看看 https://share.xiaochuankeji.cn/hybrid/share/post?pid=423835942&vid=2542343457&zy_to=applink。 謝謝",
    )
    .expect("share page");
    assert_eq!(share.as_str(), SHARE_URL);

    let short = extract_share_url("https://s.izuiyou.com/s/AbC_-123/").expect("short link");
    assert_eq!(short.as_str(), SHORT_URL);
}

#[test]
fn upgrades_http_and_strips_all_parameters_except_pid() {
    assert_eq!(
        extract_share_url(
            "http://share.xiaochuankeji.cn/hybrid/share/post?zy_to=applink&pid=423835942&vid=1#top"
        )
        .expect("http share page")
        .as_str(),
        SHARE_URL
    );
    assert_eq!(
        extract_share_url("http://s.izuiyou.com/s/AbC_-123?utm_source=copy")
            .expect("http short link")
            .as_str(),
        SHORT_URL
    );
}

#[test]
fn derives_numeric_pid_and_rejects_unsafe_or_malformed_urls() {
    let normalized = normalize_share_url(
        &Url::parse("https://share.xiaochuankeji.cn/hybrid/share/post?pid=000423835942").unwrap(),
    )
    .unwrap();
    match normalized {
        ShareTarget::Post { pid, canonical_url } => {
            assert_eq!(pid, "423835942");
            assert_eq!(canonical_url.as_str(), SHARE_URL);
        }
        ShareTarget::Short { .. } => panic!("expected post target"),
    }

    for raw in [
        "https://share.xiaochuankeji.cn/hybrid/share/post",
        "https://share.xiaochuankeji.cn/hybrid/share/post?pid=abc",
        "https://share.xiaochuankeji.cn/hybrid/share/post?pid=1&pid=2",
        "https://share.xiaochuankeji.cn/other?pid=1",
        "https://s.izuiyou.com/",
        "https://s.izuiyou.com/s/",
        "https://s.izuiyou.com/s/AbC/extras",
        "https://share.xiaochuankeji.cn.evil.test/hybrid/share/post?pid=1",
        "https://share.xiaochuankeji.cn./hybrid/share/post?pid=1",
        "https://user@jandan.net/hybrid/share/post?pid=1",
        "https://share.xiaochuankeji.cn:8443/hybrid/share/post?pid=1",
        "ftp://share.xiaochuankeji.cn/hybrid/share/post?pid=1",
        "https://share.xiaochuankeji.cn/hybrid/share/post?pid=123456789012345678901",
    ] {
        let url = Url::parse(raw).expect("test URL must parse");
        assert!(
            normalize_share_url(&url).is_err(),
            "expected rejection for {raw}"
        );
    }
    assert!(matches!(
        extract_share_url("https://www.example.com/hybrid/share/post?pid=1"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn parses_mixed_media_in_order_and_deduplicates_images() {
    let post = build(MIXED_FIXTURE, SHARE_URL, "423835942").expect("mixed fixture");
    assert_eq!(post.platform, PlatformId::Zuiyou);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.title.as_deref(), Some("混合貼文"));
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://web-f01.izuiyou.com/img/frame/id/2001?auth_key=1")
    );

    let items = post.media.iter().collect::<Vec<_>>();
    assert_eq!(items.len(), 3);
    assert!(matches!(items[0], MediaItem::Video { .. }));
    assert!(matches!(items[1], MediaItem::Image { .. }));
    assert!(matches!(items[2], MediaItem::Image { .. }));

    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://web-v01.izuiyou.com/zyvd/2001.mp4?auth_key=3",
            "https://web-f01.izuiyou.com/img/view/id/2002/sz/src?auth_key=2",
            "https://tx2.a.yximgs.com/img/2003.jpg",
        ]
    );
    let dimensions = post
        .media_sources()
        .map(|source| (source.width, source.height))
        .collect::<Vec<_>>();
    assert_eq!(
        dimensions,
        [
            (None, None),
            (Some(1080), Some(1440)),
            (Some(640), Some(480))
        ]
    );
}

#[test]
fn parses_image_only_posts_with_origin_preference() {
    let post = build(IMAGE_ONLY_FIXTURE, SHARE_URL, "423835942").expect("image fixture");
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.title.as_deref(), Some("圖文貼文"));
    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://web-f01.izuiyou.com/img/1-origin.jpg",
            "https://web-f01.izuiyou.com/img/2-540.jpg",
            "https://tbfile.izuiyou.com/img/frame/id/3?w=540",
        ]
    );
    assert_eq!(post.cover_url.as_ref().map(Url::as_str), Some(urls[0]));
}

#[test]
fn parses_video_only_posts_in_map_order() {
    let post = build(VIDEO_ONLY_FIXTURE, SHARE_URL, "423835942").expect("video fixture");
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(post.title.as_deref(), Some("影片貼文"));
    assert!(post.cover_url.is_none());
    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://web-v01.izuiyou.com/zyvd/a.mp4?auth_key=1",
            "https://jsmov2.a.yximgs.com/b.mp4",
        ]
    );
}

#[test]
fn returns_media_unavailable_for_empty_or_unreviewed_posts() {
    for fixture in [NO_MEDIA_FIXTURE, UNREVIEWED_ONLY_FIXTURE] {
        let error = build(fixture, SHARE_URL, "423835942").expect_err("no reviewed media");
        assert!(matches!(error, Error::MediaUnavailable));
    }
}

#[test]
fn maps_deleted_and_malformed_payloads() {
    let error = build(MISSING_POST_FIXTURE, SHARE_URL, "423835942")
        .expect_err("deleted post must not resolve");
    assert!(matches!(error, Error::NotFound));

    for fixture in [
        EMPTY_POST_FIXTURE,
        MISSING_POST_OTHER_FIXTURE,
        MISSING_URLS_FIXTURE,
        MISSING_VIDEO_FIXTURE,
    ] {
        let error = build(fixture, SHARE_URL, "423835942")
            .expect_err("malformed payload must be an upstream change");
        assert!(matches!(error, Error::UpstreamChanged));
    }
}

#[test]
fn redirects_stay_on_reviewed_zuiyou_hosts() {
    let upgraded = validate_redirect(Url::parse("http://s.izuiyou.com/s/AbC_-123").unwrap())
        .expect("same-host HTTP redirect is upgraded");
    assert_eq!(upgraded.as_str(), SHORT_URL);

    for raw in [
        "https://apps.apple.com/app/id942443472",
        "https://share.xiaochuankeji.cn.evil.test/hybrid/share/post?pid=1",
        "http://unreviewed.example.com/hybrid/share/post?pid=1",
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
