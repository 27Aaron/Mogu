use std::time::Instant;

use reqwest::StatusCode;
use url::Url;

use super::{
    WeiboResolver,
    parse::{build_status, build_tv},
    resolver::{map_status, short_link_target, validate_redirect},
    share::{ShareTarget, extract_share_url, normalize_share_url},
};
use crate::{
    Error, PlatformId, Result,
    model::{ContentKind, MediaItem, ResolvedPost},
};

const IMAGES: &[u8] = include_bytes!("../../../tests/fixtures/weibo/status_images.json");
const VIDEO: &[u8] = include_bytes!("../../../tests/fixtures/weibo/status_video.json");
const MIXED: &[u8] = include_bytes!("../../../tests/fixtures/weibo/status_mixed.json");
const RETWEET: &[u8] = include_bytes!("../../../tests/fixtures/weibo/status_retweet.json");
const DELETED: &[u8] = include_bytes!("../../../tests/fixtures/weibo/status_deleted.json");
const EMPTY: &[u8] = include_bytes!("../../../tests/fixtures/weibo/status_empty.json");
const NO_MEDIA: &[u8] = include_bytes!("../../../tests/fixtures/weibo/status_no_media.json");
const UNREVIEWED: &[u8] = include_bytes!("../../../tests/fixtures/weibo/status_unreviewed.json");
const MISSING_PIC: &[u8] = include_bytes!("../../../tests/fixtures/weibo/status_missing_pic.json");
const GIFS_ONLY: &[u8] = include_bytes!("../../../tests/fixtures/weibo/status_gifs_only.json");
const MIX_VIDEOS_ONLY: &[u8] =
    include_bytes!("../../../tests/fixtures/weibo/status_mix_videos_only.json");
const PLAYBACK_FALLBACKS: &[u8] =
    include_bytes!("../../../tests/fixtures/weibo/status_playback_fallbacks.json");
const NULL_PLAYBACK: &[u8] =
    include_bytes!("../../../tests/fixtures/weibo/status_null_playback.json");
const TV_VIDEO: &[u8] = include_bytes!("../../../tests/fixtures/weibo/tv_video.json");
const TV_FALLBACKS: &[u8] = include_bytes!("../../../tests/fixtures/weibo/tv_fallbacks.json");
const TV_MISSING: &[u8] = include_bytes!("../../../tests/fixtures/weibo/tv_missing.json");
const TV_BAD_CODE: &[u8] = include_bytes!("../../../tests/fixtures/weibo/tv_bad_code.json");
const TV_MISSING_DATA: &[u8] = include_bytes!("../../../tests/fixtures/weibo/tv_missing_data.json");
const TV_UNREVIEWED: &[u8] = include_bytes!("../../../tests/fixtures/weibo/tv_unreviewed.json");

const STATUS_URL: &str = "https://weibo.com/detail/4588187286771006";
const TV_URL: &str = "https://weibo.com/tv/show/1034:5307969483767845";

fn build_status_fixture(fixture: &[u8], raw: &str, id: &str) -> Result<ResolvedPost> {
    build_status(
        fixture,
        Url::parse(raw).expect("test URL must parse"),
        id.to_owned(),
    )
}

fn build_tv_fixture(fixture: &[u8], raw: &str, oid: &str) -> Result<ResolvedPost> {
    build_tv(
        fixture,
        Url::parse(raw).expect("test URL must parse"),
        oid.to_owned(),
    )
}

#[test]
fn extracts_status_mobile_and_tv_urls() {
    assert_eq!(
        extract_share_url("https://weibo.com/1234567890/Nexample")
            .unwrap()
            .as_str(),
        "https://weibo.com/detail/Nexample"
    );
    assert_eq!(
        extract_share_url("https://weibo.com/detail/4588187286771006?from=page#top")
            .unwrap()
            .as_str(),
        STATUS_URL
    );
    assert_eq!(
        extract_share_url("https://m.weibo.cn/status/4588187286771006")
            .unwrap()
            .as_str(),
        STATUS_URL
    );
    assert_eq!(
        extract_share_url("https://m.weibo.cn/detail/4588187286771006")
            .unwrap()
            .as_str(),
        STATUS_URL
    );
    assert_eq!(
        extract_share_url("https://weibo.com/tv/show/1034:5307969483767845")
            .unwrap()
            .as_str(),
        TV_URL
    );
    assert_eq!(
        extract_share_url("https://video.weibo.com/show?fid=1034:5307969483767845")
            .unwrap()
            .as_str(),
        TV_URL
    );
}

#[test]
fn extracts_mapp_short_links_without_query() {
    let short = extract_share_url("https://mapp.api.weibo.cn/fx/AbC123?from=weibo#x").unwrap();
    assert_eq!(short.as_str(), "https://mapp.api.weibo.cn/fx/AbC123");
}

#[test]
fn upgrades_http_and_rejects_unsupported_urls() {
    assert_eq!(
        extract_share_url("http://weibo.com/detail/4588187286771006")
            .unwrap()
            .as_str(),
        STATUS_URL
    );
    for raw in [
        "https://weibo.com/u/1234567890",
        "https://weibo.com/ttarticle/p/show?id=2309405312350592041114",
        "https://weibo.com/detail/123",
        "https://weibo.com/detail/abcdefghijklmnopqrstu",
        "https://weibo.com.evil.test/detail/4588187286771006",
        "https://weibo.com./detail/4588187286771006",
        "https://user@jandan.net/detail/4588187286771006",
        "https://weibo.com:8443/detail/4588187286771006",
        "ftp://weibo.com/detail/4588187286771006",
        "https://video.weibo.com/show",
        "https://mapp.api.weibo.cn/",
    ] {
        let url = Url::parse(raw).expect("test URL must parse");
        assert!(
            normalize_share_url(&url).is_err(),
            "expected rejection for {raw}"
        );
    }
    assert!(matches!(
        extract_share_url("https://www.example.com/detail/4588187286771006"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn normalizes_status_and_tv_targets() {
    match normalize_share_url(&Url::parse(STATUS_URL).unwrap()).unwrap() {
        ShareTarget::Status { id, canonical_url } => {
            assert_eq!(id, "4588187286771006");
            assert_eq!(canonical_url.as_str(), STATUS_URL);
        }
        _ => panic!("expected status target"),
    }
    match normalize_share_url(&Url::parse(TV_URL).unwrap()).unwrap() {
        ShareTarget::Tv { oid, canonical_url } => {
            assert_eq!(oid, "1034:5307969483767845");
            assert_eq!(canonical_url.as_str(), TV_URL);
        }
        _ => panic!("expected tv target"),
    }
}

#[test]
fn parses_gif_and_live_photo_media_in_order() {
    let post = build_status_fixture(IMAGES, STATUS_URL, "4588187286771006").expect("images");
    assert_eq!(post.platform, PlatformId::Weibo);
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.title.as_deref(), Some("第一行標題"));
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://wx1.sinaimg.cn/large/one.jpg")
    );

    let items = post.media.iter().collect::<Vec<_>>();
    assert_eq!(items.len(), 3);
    assert!(matches!(items[0], MediaItem::Image { .. }));
    assert!(matches!(items[1], MediaItem::Animation { .. }));
    assert!(matches!(items[2], MediaItem::LivePhoto { .. }));
    assert!(post.content.as_deref().unwrap().contains("第一行標題"));

    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://wx1.sinaimg.cn/large/one.jpg",
            "https://g.us.sinaimg.cn/gif.mp4?auth=1",
            "https://wx3.sinaimg.cn/large/three.jpg",
            "https://f.video.weibocdn.com/live.mp4?auth=2",
        ]
    );
    let sources = post.media_sources().collect::<Vec<_>>();
    assert_eq!(
        (sources[0].width, sources[0].height),
        (Some(800), Some(600))
    );
    assert_eq!(
        (sources[1].width, sources[1].height),
        (Some(400), Some(400))
    );
    assert_eq!(
        (sources[2].width, sources[2].height),
        (Some(1080), Some(1440))
    );
    assert_eq!(
        (sources[3].width, sources[3].height),
        (Some(1080), Some(1440))
    );
}

#[test]
fn parses_gif_only_posts_as_independent_animations_and_live_photos() {
    let post = build_status_fixture(GIFS_ONLY, STATUS_URL, "4588187286771006").expect("gifs");
    assert_eq!(post.kind, ContentKind::Mixed);
    assert_eq!(post.media.len(), 3);
    assert!(matches!(post.media[0], MediaItem::Animation { .. }));
    assert!(matches!(post.media[1], MediaItem::LivePhoto { .. }));
    assert!(matches!(post.media[2], MediaItem::Animation { .. }));
    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://g.us.sinaimg.cn/gif-one.mp4?auth=1",
            "https://wx2.sinaimg.cn/large/live-two.jpg",
            "https://f.video.weibocdn.com/live-two.mp4?auth=2",
            "https://g.us.sinaimg.cn/gif-three.mp4?auth=3",
        ]
    );
    assert!(post.video_fallbacks().is_empty());
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://wx1.sinaimg.cn/thumb/gif-one.jpg")
    );
}

#[test]
fn videos_only_mix_keeps_each_items_own_fallbacks() {
    let post =
        build_status_fixture(MIX_VIDEOS_ONLY, STATUS_URL, "4588187286771006").expect("videos");
    assert_eq!(post.kind, ContentKind::Mixed);
    let items = post.media.iter().collect::<Vec<_>>();
    assert_eq!(items.len(), 2);

    let (first, first_fallbacks) = items[0].as_video().expect("first video");
    assert_eq!(
        first.url.as_str(),
        "https://f.video.weibocdn.com/clip-a.mp4?auth=1"
    );
    assert_eq!(first.size_hint, Some(5_000_000));
    assert_eq!(
        first_fallbacks
            .iter()
            .map(|source| source.url.as_str())
            .collect::<Vec<_>>(),
        ["https://f.video.weibocdn.com/clip-a-hd.mp4"]
    );

    let (second, second_fallbacks) = items[1].as_video().expect("second video");
    assert_eq!(
        second.url.as_str(),
        "https://f.video.weibocdn.com/clip-b.mp4?auth=2"
    );
    // The second clip is not a fallback of the first one any more.
    assert!(second_fallbacks.is_empty());
}

#[test]
fn parses_page_video_quality_fields() {
    let post = build_status_fixture(VIDEO, STATUS_URL, "4588187286771006").expect("video");
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(post.title.as_deref(), Some("影片貼文"));
    let video = post.require_primary_video().expect("video source");
    assert_eq!(
        video.url.as_str(),
        "https://f.video.weibocdn.com/video.mp4?auth=1"
    );
    assert_eq!((video.width, video.height), (Some(1280), Some(720)));
    assert_eq!(video.bitrate_bps, Some(1_500_000));
    assert_eq!(video.size_hint, Some(5_000_000));
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://wx4.sinaimg.cn/large/cover.jpg")
    );
    // The HD and SD MP4 URLs stay ordered as fallbacks of the same file.
    assert_eq!(
        post.video_fallbacks()
            .iter()
            .map(|source| source.url.as_str())
            .collect::<Vec<_>>(),
        [
            "https://f.video.weibocdn.com/fallback-hd.mp4",
            "https://f.video.weibocdn.com/fallback-sd.mp4"
        ]
    );
}

#[test]
fn skips_unreviewed_playback_entries_and_keeps_reviewed_fallbacks() {
    let post =
        build_status_fixture(PLAYBACK_FALLBACKS, STATUS_URL, "4588187286771006").expect("video");
    assert_eq!(post.kind, ContentKind::Video);
    let video = post.require_primary_video().expect("video source");
    assert_eq!(
        video.url.as_str(),
        "https://f.video.weibocdn.com/reviewed.mp4?auth=2"
    );
    assert_eq!((video.width, video.height), (Some(1280), Some(720)));
    assert_eq!(video.bitrate_bps, Some(1_500_000));
    // `prefetch_size` is a read-ahead chunk, not this file's length.
    assert_eq!(video.size_hint, None);
    assert_eq!(
        post.video_fallbacks()
            .iter()
            .map(|source| source.url.as_str())
            .collect::<Vec<_>>(),
        [
            "https://f.video.weibocdn.com/fallback-hd.mp4",
            "https://f.video.weibocdn.com/fallback-sd.mp4"
        ]
    );
    assert!(post.cover_url.is_none(), "unreviewed cover must be dropped");
}

#[test]
fn null_playback_list_falls_back_to_mp4_urls() {
    let post = build_status_fixture(NULL_PLAYBACK, STATUS_URL, "4588187286771006").expect("video");
    assert_eq!(post.kind, ContentKind::Video);
    let video = post.require_primary_video().expect("video source");
    assert_eq!(
        video.url.as_str(),
        "https://f.video.weibocdn.com/hd-only.mp4?auth=1"
    );
    assert_eq!(video.size_hint, None);
    assert!(post.video_fallbacks().is_empty());
}

#[test]
fn parses_mixed_media_order_and_cover() {
    let post = build_status_fixture(MIXED, STATUS_URL, "4588187286771006").expect("mixed");
    assert_eq!(post.kind, ContentKind::Mixed);
    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://wx1.sinaimg.cn/large/a.jpg",
            "https://f.video.weibocdn.com/clip.mp4?auth=3",
            "https://wx3.sinaimg.cn/large/b.jpg",
        ]
    );
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://wx1.sinaimg.cn/large/a.jpg")
    );
    let sources = post.media_sources().collect::<Vec<_>>();
    assert_eq!(sources[1].bitrate_bps, Some(800_000));
    assert_eq!(sources[1].size_hint, Some(1_000_000));
}

#[test]
fn falls_back_to_retweeted_media_only_without_original_media() {
    let post = build_status_fixture(RETWEET, STATUS_URL, "4588187286771006").expect("retweet");
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.title.as_deref(), Some("轉發內容"));
    assert_eq!(
        post.media_sources()
            .next()
            .map(|source| source.url.as_str()),
        Some("https://wx2.sinaimg.cn/large/retweet.jpg")
    );
}

#[test]
fn maps_deleted_empty_and_missing_status_structures() {
    let error = build_status_fixture(DELETED, STATUS_URL, "4588187286771006").expect_err("deleted");
    assert!(matches!(error, Error::NotFound));

    for fixture in [EMPTY, MISSING_PIC] {
        let error = build_status_fixture(fixture, STATUS_URL, "4588187286771006")
            .expect_err("malformed status");
        assert!(matches!(error, Error::UpstreamChanged));
    }

    let text_post =
        build_status_fixture(NO_MEDIA, STATUS_URL, "4588187286771006").expect("text-only status");
    assert_eq!(text_post.kind, ContentKind::Text);
    assert_eq!(text_post.content.as_deref(), Some("只有文字"));
    assert!(text_post.media.is_empty());

    let error = build_status_fixture(UNREVIEWED, STATUS_URL, "4588187286771006")
        .expect_err("unreviewed media");
    assert!(matches!(error, Error::MediaUnavailable));
}

#[test]
fn parses_tv_video_and_maps_tv_errors() {
    let post = build_tv_fixture(TV_VIDEO, TV_URL, "1034:5307969483767845").expect("tv");
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(post.title.as_deref(), Some("#話題# 影片標題"));
    let video = post.require_primary_video().expect("tv video");
    assert_eq!(
        video.url.as_str(),
        "https://f.video.weibocdn.com/tv-1080.mp4?auth=1"
    );
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://wx2.sinaimg.cn/large/tv-cover.jpg")
    );
    // Lower qualities stay as fallbacks labelled with their upstream key.
    let fallbacks = post.video_fallbacks();
    assert_eq!(fallbacks.len(), 1);
    assert_eq!(
        fallbacks[0].url.as_str(),
        "https://f.video.weibocdn.com/tv-480.mp4"
    );
    assert_eq!(fallbacks[0].label.as_deref(), Some("标清 480P"));

    for fixture in [TV_MISSING, TV_BAD_CODE] {
        let error = build_tv_fixture(fixture, TV_URL, "1034:5307969483767845")
            .expect_err("missing tv content");
        assert!(matches!(error, Error::NotFound));
    }
    let error = build_tv_fixture(TV_MISSING_DATA, TV_URL, "1034:5307969483767845")
        .expect_err("missing tv data");
    assert!(matches!(error, Error::UpstreamChanged));
    let error = build_tv_fixture(TV_UNREVIEWED, TV_URL, "1034:5307969483767845")
        .expect_err("unreviewed tv media");
    assert!(matches!(error, Error::MediaUnavailable));
}

#[test]
fn tv_videos_skip_unreviewed_qualities() {
    let post = build_tv_fixture(TV_FALLBACKS, TV_URL, "1034:5307969483767845").expect("tv");
    assert_eq!(post.kind, ContentKind::Video);
    let video = post.require_primary_video().expect("tv video");
    assert_eq!(
        video.url.as_str(),
        "https://f.video.weibocdn.com/tv-1080.mp4?auth=1"
    );
    assert_eq!(video.label.as_deref(), Some("高清 1080P"));
    let fallbacks = post.video_fallbacks();
    assert_eq!(
        fallbacks
            .iter()
            .map(|source| source.url.as_str())
            .collect::<Vec<_>>(),
        ["https://f.video.weibocdn.com/tv-480.mp4"]
    );
    assert_eq!(fallbacks[0].label.as_deref(), Some("标清 480P"));
}

#[test]
fn short_links_landing_off_content_are_unsupported_urls() {
    for raw in [
        "https://weibo.com/",
        "https://weibo.com/u/1234567890",
        "https://weibo.com/ttarticle/p/show?id=2309405312350592041114",
        // A short link that lands on another short link never became content.
        "https://mapp.api.weibo.cn/fx/AbC123",
    ] {
        let url = Url::parse(raw).expect("test URL must parse");
        assert!(
            matches!(short_link_target(&url), Err(Error::UnsupportedUrl)),
            "expected an unsupported-link error for {raw}"
        );
    }

    match short_link_target(&Url::parse(STATUS_URL).unwrap()).expect("status landing") {
        ShareTarget::Status { id, .. } => assert_eq!(id, "4588187286771006"),
        _ => panic!("expected status target"),
    }
    assert!(matches!(
        short_link_target(&Url::parse(TV_URL).unwrap()),
        Ok(ShareTarget::Tv { .. })
    ));
}

#[test]
fn redirects_stay_on_reviewed_weibo_hosts() {
    let upgraded = validate_redirect(Url::parse("http://m.weibo.cn/status/123456789").unwrap())
        .expect("same-host HTTP redirect is upgraded");
    assert_eq!(upgraded.as_str(), "https://m.weibo.cn/status/123456789");

    for raw in [
        "https://apps.apple.com/app/id1",
        "https://weibo.com.evil.test/detail/4588187286771006",
        "http://unreviewed.example.com/detail/1",
    ] {
        assert!(
            validate_redirect(Url::parse(raw).unwrap()).is_err(),
            "expected redirect rejection for {raw}"
        );
    }
}

#[test]
fn resolver_debug_does_not_expose_a_visitor_cookie() {
    let resolver = WeiboResolver::new().expect("resolver");
    // A cached cookie must not leak through the resolver's `Debug` output.
    resolver
        .visitor_cache()
        .store_for_test("SUB=sample-secret; SUBP=sample-secret", Instant::now());
    let debug = format!("{resolver:?}");
    assert!(!debug.contains("SUB="));
    assert!(!debug.contains("SUBP="));
    assert!(!debug.contains("sample-secret"));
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
        map_status(StatusCode::from_u16(418).unwrap()),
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
