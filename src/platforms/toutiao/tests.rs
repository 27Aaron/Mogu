use reqwest::StatusCode;
use serde_json::Value;
use url::Url;

use super::{
    ToutiaoResolver,
    parse::{
        article_descriptors, build_article_post, build_micro_post, build_video_post, image_item,
        video_item,
    },
    resolver::{is_micro_post, map_status, short_link_target, validate_redirect},
    share::{ShareTarget, extract_share_url, normalize_share_url},
    vod::{PlayInfo, decode_play_info_token, map_vod_error, select_reviewed},
};
use crate::{
    Error, PlatformId,
    model::{ContentKind, MediaItem, MediaSource, MediaSourceKind, VideoCodec},
};

const ARTICLE_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/article.json");
const MICRO_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/micro_post.json");
const VIDEO_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/video_post.json");
const VOD_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/vod.json");
const VOD_MIXED_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/toutiao/vod_mixed_hosts.json");
const VOD_ERROR_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/vod_error.json");
const TEXT_ONLY_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/text_only.json");
const ARTICLE_VIDEOS_ONLY_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/toutiao/article_videos_only.json");
const ARTICLE_FAILED_VIDEO_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/toutiao/article_failed_video.json");
const ARTICLE_FAILED_VIDEO_ONLY_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/toutiao/article_failed_video_only.json");
const THREAD_NULL_FIXTURE: &[u8] =
    include_bytes!("../../../tests/fixtures/toutiao/thread_null.json");

const ARTICLE_ID: &str = "7714217577257386559";
const ARTICLE_URL: &str = "https://www.toutiao.com/article/7714217577257386559/";
const VIDEO_URL: &str = "https://www.toutiao.com/video/7273709263993471547/";
const MICRO_URL: &str = "https://www.toutiao.com/w/7714217577257386559/";

fn data(fixture: &[u8]) -> Value {
    serde_json::from_slice::<Value>(fixture)
        .expect("fixture JSON")
        .get("data")
        .cloned()
        .expect("fixture data")
}

fn source(raw: &str) -> MediaSource {
    MediaSource {
        url: Url::parse(raw).expect("test URL"),
        codec: VideoCodec::Unknown,
        provenance: MediaSourceKind::Direct,
        width: None,
        height: None,
        size_hint: None,
        decode_key: None,
        label: None,
        bitrate_bps: None,
        duration_secs: None,
        thumb_url: None,
    }
}

fn play_info() -> PlayInfo {
    PlayInfo {
        url: Url::parse("https://v26-cha.toutiaovod.com/best.mp4").unwrap(),
        width: Some(1920),
        height: Some(1080),
        size: Some(300),
        fallbacks: vec![source("https://v3-cha.toutiaovod.com/backup.mp4")],
    }
}

fn second_play_info() -> PlayInfo {
    PlayInfo {
        url: Url::parse("https://v26-cha.toutiaovod.com/second.mp4").unwrap(),
        width: Some(1280),
        height: Some(720),
        size: Some(120),
        fallbacks: vec![source("https://v3-default.ixigua.com/second-backup.mp4")],
    }
}

fn play_infos(fixture: &[u8]) -> Vec<Value> {
    serde_json::from_slice::<Value>(fixture)
        .expect("VOD fixture")
        .get("Result")
        .and_then(|result| result.get("Data"))
        .and_then(|data| data.get("PlayInfoList"))
        .and_then(Value::as_array)
        .expect("PlayInfoList")
        .clone()
}

fn urls(sources: &[MediaSource]) -> Vec<&str> {
    sources.iter().map(|entry| entry.url.as_str()).collect()
}

#[test]
fn extracts_content_and_short_links() {
    assert_eq!(
        extract_share_url("https://www.toutiao.com/article/7714217577257386559")
            .unwrap()
            .as_str(),
        ARTICLE_URL
    );
    assert_eq!(
        extract_share_url("https://m.toutiao.com/video/7273709263993471547/")
            .unwrap()
            .as_str(),
        VIDEO_URL
    );
    assert_eq!(
        extract_share_url("https://www.toutiao.com/w/7714217577257386559/")
            .unwrap()
            .as_str(),
        MICRO_URL
    );
    assert_eq!(
        extract_share_url("https://www.toutiao.com/group/7714217577257386559/")
            .unwrap()
            .as_str(),
        ARTICLE_URL
    );
    assert_eq!(
        extract_share_url("https://www.toutiao.com/item/7714217577257386559/")
            .unwrap()
            .as_str(),
        ARTICLE_URL
    );
    assert_eq!(
        extract_share_url("https://www.toutiao.com/a7714217577257386559/")
            .unwrap()
            .as_str(),
        ARTICLE_URL
    );
    assert_eq!(
        extract_share_url("https://www.toutiao.com/i7714217577257386559/")
            .unwrap()
            .as_str(),
        ARTICLE_URL
    );
    assert_eq!(
        extract_share_url("https://www.toutiao.com/is/AbC123/")
            .unwrap()
            .as_str(),
        "https://www.toutiao.com/is/AbC123"
    );
}

#[test]
fn upgrades_http_and_rejects_unsupported_urls() {
    assert_eq!(
        extract_share_url("http://www.toutiao.com/article/7714217577257386559?utm_source=copy")
            .unwrap()
            .as_str(),
        ARTICLE_URL
    );
    for raw in [
        "https://www.toutiao.com/c/user/123",
        "https://www.toutiao.com/article/",
        "https://www.toutiao.com/article/abc",
        "https://www.toutiao.com/is/",
        "https://www.toutiao.com.evil.test/article/7714217577257386559",
        "https://www.toutiao.com./article/7714217577257386559",
        "https://user@jandan.net/article/7714217577257386559",
        "https://www.toutiao.com:8443/article/7714217577257386559",
        "ftp://www.toutiao.com/article/7714217577257386559",
    ] {
        let url = Url::parse(raw).expect("test URL must parse");
        assert!(
            normalize_share_url(&url).is_err(),
            "expected rejection for {raw}"
        );
    }
    assert!(matches!(
        extract_share_url("https://www.example.com/article/7714217577257386559"),
        Err(Error::UnsupportedUrl)
    ));
}

#[test]
fn normalizes_content_hints() {
    match normalize_share_url(&Url::parse(VIDEO_URL).unwrap()).unwrap() {
        ShareTarget::Content { canonical_url, .. } => {
            assert_eq!(canonical_url.as_str(), VIDEO_URL);
        }
        _ => panic!("expected content target"),
    }
    match normalize_share_url(&Url::parse(MICRO_URL).unwrap()).unwrap() {
        ShareTarget::Content { canonical_url, .. } => {
            assert_eq!(canonical_url.as_str(), MICRO_URL);
        }
        _ => panic!("expected content target"),
    }
}

#[test]
fn article_descriptors_keep_document_order_and_drop_unsafe_urls() {
    let data = data(ARTICLE_FIXTURE);
    let html = data.get("content").and_then(Value::as_str).unwrap();
    let base = Url::parse(ARTICLE_URL).unwrap();
    let (descriptors, content) = article_descriptors(html, &base).expect("article descriptors");

    assert_eq!(descriptors.len(), 3);
    match &descriptors[0] {
        super::parse::MediaDescriptor::Image { url, width, height } => {
            assert_eq!(url.as_str(), "https://p3-sign.toutiaoimg.com/img/one.jpg");
            assert_eq!((*width, *height), (Some(800), Some(600)));
        }
        _ => panic!("expected first image"),
    }
    assert!(matches!(
        &descriptors[1],
        super::parse::MediaDescriptor::Video { .. }
    ));
    match &descriptors[2] {
        super::parse::MediaDescriptor::Image { url, .. } => {
            assert_eq!(url.as_str(), "https://p9-sign.toutiaoimg.com/img/two.jpg");
        }
        _ => panic!("expected second image"),
    }

    let content = content.expect("article Markdown");
    assert!(content.contains("第一段正文。"), "content: {content}");
    assert!(content.contains("第二段正文。"), "content: {content}");
    // Image links use Traditional Chinese like the other article adapters.
    assert!(
        content.contains("![Image](https://p3-sign.toutiaoimg.com/img/one.jpg)"),
        "content: {content}"
    );
    assert!(!content.contains("![图片]("), "content: {content}");
    assert!(
        !content.contains("unreviewed.example.com")
            && !content.contains("data:image")
            && !content.contains("box.jpg")
            && !content.contains("影片占位"),
        "unsafe or video-box content leaked into content: {content}"
    );
}

#[test]
fn decodes_tokens_and_selects_the_best_play_info() {
    assert_eq!(
        decode_play_info_token(
            "eyJHZXRQbGF5SW5mb1Rva2VuIjoiRkFLRS1UT0tFTi0xMjMiLCJWZXJzaW9uIjoiMjAxOS0wMy0xNSJ9"
        )
        .unwrap(),
        "FAKE-TOKEN-123"
    );

    let play_infos = play_infos(VOD_FIXTURE);
    let selected = select_reviewed(&play_infos).expect("best play info");
    assert_eq!(
        selected.url.as_str(),
        "https://v26-cha.toutiaovod.com/best.mp4"
    );
    assert_eq!((selected.width, selected.height), (Some(1920), Some(1080)));
    assert_eq!(selected.size, Some(300));
    // Every other reviewed candidate stays available, best first.
    assert_eq!(
        urls(&selected.fallbacks),
        [
            "https://v26-cha.toutiaovod.com/mid.mp4",
            "https://v9-v-mps-tt.toutiao.com/low.mp4",
        ]
    );

    let error: Value = serde_json::from_slice(VOD_ERROR_FIXTURE).unwrap();
    let error = error
        .get("ResponseMetadata")
        .and_then(|metadata| metadata.get("Error"))
        .unwrap();
    assert!(matches!(map_vod_error(error), Error::NotFound));
}

#[test]
fn reviewed_hosts_win_over_the_ranked_best_play_info() {
    // The highest-quality entry sits on an unreviewed cluster, as does the
    // main URL of the second entry; only their backups are reviewed.
    let selected = select_reviewed(&play_infos(VOD_MIXED_FIXTURE)).expect("reviewed candidate");
    assert_eq!(
        selected.url.as_str(),
        "https://v26-cha.toutiaovod.com/mid-backup.mp4"
    );
    assert_eq!((selected.width, selected.height), (Some(1920), Some(1080)));
    assert_eq!(selected.size, Some(200));
    assert_eq!(
        urls(&selected.fallbacks),
        [
            "https://v3-cha.toutiaovod.com/low.mp4?sign=1",
            "https://v3-default.ixigua.com/low-backup.mp4",
        ]
    );
    assert!(
        selected
            .fallbacks
            .iter()
            .all(|entry| entry.height == Some(720) && entry.size_hint == Some(100))
    );
}

#[test]
fn unreviewed_play_infos_have_no_candidate() {
    let mut only_unreviewed = play_infos(VOD_MIXED_FIXTURE);
    only_unreviewed.truncate(1);
    for entry in &mut only_unreviewed {
        entry["MainPlayUrl"] = Value::String("http://v6-cha.toutiaovod.com/a.mp4".into());
        entry["BackupPlayUrl"] = Value::String("https://unreviewed.example.com/b.mp4".into());
    }
    assert!(select_reviewed(&only_unreviewed).is_none());

    let mut duplicates = play_infos(VOD_MIXED_FIXTURE);
    duplicates.truncate(1);
    duplicates[0]["BackupPlayUrl"] = duplicates[0]["MainPlayUrl"].clone();
    let selected = select_reviewed(&duplicates).expect("reviewed candidate");
    assert_eq!(
        selected.url.as_str(),
        "https://v3-cha.toutiaovod.com/low.mp4?sign=1"
    );
    assert!(
        selected.fallbacks.is_empty(),
        "a repeated URL is not a fallback"
    );
}

#[test]
fn builds_micro_posts_with_ordered_images() {
    let data = data(MICRO_FIXTURE);
    let post = build_micro_post(&data, ARTICLE_ID.to_owned()).expect("micro post");
    assert_eq!(post.platform, PlatformId::Toutiao);
    assert_eq!(post.kind, ContentKind::ImageSet);
    assert_eq!(post.title.as_deref(), Some("第一行標題"));
    let content = post.content.as_deref().expect("micro content");
    assert!(
        content.contains("第一行標題\n第二行正文"),
        "content: {content}"
    );
    assert!(
        content.contains("![Image](https://p3-sign.toutiaoimg.com/img/a.jpg)"),
        "content: {content}"
    );
    assert!(
        content.contains("![Image](https://p9-sign.toutiaoimg.com/img/b.jpg)"),
        "content: {content}"
    );
    assert!(!content.contains("![图片]("), "content: {content}");
    let urls = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        urls,
        [
            "https://p3-sign.toutiaoimg.com/img/a.jpg",
            "https://p9-sign.toutiaoimg.com/img/b.jpg",
        ]
    );
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://p3-sign.toutiaoimg.com/img/a.jpg")
    );
}

#[test]
fn builds_video_posts_with_quality_fields_and_cover() {
    let data = data(VIDEO_FIXTURE);
    let post = build_video_post(&data, &play_info(), "7273709263993471547".to_owned())
        .expect("video post");
    assert_eq!(post.kind, ContentKind::Video);
    assert_eq!(post.title.as_deref(), Some("示例影片"));
    let video = post.require_primary_video().expect("video source");
    assert_eq!(
        video.url.as_str(),
        "https://v26-cha.toutiaovod.com/best.mp4"
    );
    assert_eq!((video.width, video.height), (Some(1920), Some(1080)));
    assert_eq!(video.size_hint, Some(300));
    // Lower-quality and backup sources of the same video stay as fallbacks.
    assert_eq!(
        urls(post.video_fallbacks()),
        ["https://v3-cha.toutiaovod.com/backup.mp4"]
    );
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://p3-sign.toutiaoimg.com/img/poster.jpg")
    );
}

#[test]
fn builds_mixed_article_posts_in_document_order() {
    let data = data(ARTICLE_FIXTURE);
    let html = data.get("content").and_then(Value::as_str).unwrap();
    let base = Url::parse(ARTICLE_URL).unwrap();
    let (descriptors, content) = article_descriptors(html, &base).expect("descriptors");
    let mut media = Vec::new();
    for descriptor in descriptors {
        match descriptor {
            super::parse::MediaDescriptor::Image { url, width, height } => {
                media.push(image_item(url, width, height));
            }
            super::parse::MediaDescriptor::Video { .. } => {
                media.push(video_item(&play_info()));
            }
        }
    }
    let post =
        build_article_post(&data, media, content, ARTICLE_ID.to_owned()).expect("article post");
    assert_eq!(post.kind, ContentKind::Mixed);
    let items = post.media.iter().collect::<Vec<_>>();
    assert_eq!(items.len(), 3);
    assert!(matches!(items[0], MediaItem::Image { .. }));
    assert!(matches!(items[1], MediaItem::Video { .. }));
    assert!(matches!(items[2], MediaItem::Image { .. }));
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://p3-sign.toutiaoimg.com/img/one.jpg")
    );
}

#[test]
fn builds_videos_only_articles_as_independent_items() {
    let data = data(ARTICLE_VIDEOS_ONLY_FIXTURE);
    let html = data.get("content").and_then(Value::as_str).unwrap();
    let base = Url::parse(ARTICLE_URL).unwrap();
    let (descriptors, content) = article_descriptors(html, &base).expect("descriptors");
    assert_eq!(descriptors.len(), 2, "two embeds and no usable image");
    // Tokens need the network, so stand in two play infos that each carry
    // their own fallback.
    let media = vec![video_item(&play_info()), video_item(&second_play_info())];
    let post =
        build_article_post(&data, media, content, ARTICLE_ID.to_owned()).expect("article post");

    // Two embeds are two files, not one video with the other as a "quality".
    assert_eq!(post.kind, ContentKind::Mixed);
    let items = post.media.iter().collect::<Vec<_>>();
    assert_eq!(items.len(), 2);
    let (first, first_fallbacks) = items[0].as_video().expect("first video");
    assert_eq!(
        first.url.as_str(),
        "https://v26-cha.toutiaovod.com/best.mp4"
    );
    assert_eq!(
        urls(first_fallbacks),
        ["https://v3-cha.toutiaovod.com/backup.mp4"]
    );
    let (second, second_fallbacks) = items[1].as_video().expect("second video");
    assert_eq!(
        second.url.as_str(),
        "https://v26-cha.toutiaovod.com/second.mp4"
    );
    assert_eq!(
        urls(second_fallbacks),
        ["https://v3-default.ixigua.com/second-backup.mp4"]
    );
    assert_eq!(
        post.cover_url.as_ref().map(Url::as_str),
        Some("https://p3-sign.toutiaoimg.com/img/two-videos-poster.jpg")
    );
}

#[tokio::test]
async fn a_failed_embedded_video_does_not_abort_the_article() {
    let resolver = ToutiaoResolver::new().expect("resolver");
    let base = Url::parse(ARTICLE_URL).unwrap();

    // The token is not decodable, so the video fails before any request.
    let post = resolver
        .build_article(
            &data(ARTICLE_FAILED_VIDEO_FIXTURE),
            base.clone(),
            ARTICLE_ID,
        )
        .await
        .expect("article without its video");
    assert_eq!(post.kind, ContentKind::ImageSet);
    let kept = post
        .media_sources()
        .map(|source| source.url.as_str())
        .collect::<Vec<_>>();
    assert_eq!(kept, ["https://p3-sign.toutiaoimg.com/img/kept.jpg"]);
    let content = post.content.as_deref().expect("text is kept");
    assert!(
        content.contains("影片前文") && content.contains("影片後文"),
        "content: {content}"
    );

    // With nothing else usable, the video error is still reported.
    let error = resolver
        .build_article(
            &data(ARTICLE_FAILED_VIDEO_ONLY_FIXTURE),
            base.clone(),
            ARTICLE_ID,
        )
        .await
        .expect_err("nothing usable remains");
    assert!(matches!(error, Error::UpstreamChanged));

    // A pure text article (no failed video embeds) resolves as RichText.
    let text_post = resolver
        .build_article(&data(TEXT_ONLY_FIXTURE), base, ARTICLE_ID)
        .await
        .expect("text-only article should resolve as RichText");
    assert_eq!(text_post.kind, ContentKind::RichText);
    assert!(text_post.media.is_empty());
    assert!(text_post.content.is_some());
}

#[test]
fn deeply_nested_articles_return_a_typed_error() {
    let base = Url::parse(ARTICLE_URL).unwrap();
    let nested = |levels: usize| {
        let mut html = "<div>".repeat(levels);
        html.push('x');
        html.push_str(&"</div>".repeat(levels));
        html
    };

    // A few thousand levels: far past both caps, small enough to stay safe.
    // Each shape used to overflow the stack somewhere in the pipeline.
    // `MediaDescriptor` carries a video token and has no `Debug` impl, so the
    // error is taken out of the result instead of `expect_err`.
    for html in [
        nested(3000),
        format!("{}x", "<table><tr><td>".repeat(1000)),
        format!("{}x", "<blockquote>".repeat(5000)),
    ] {
        let error = article_descriptors(&html, &base)
            .err()
            .expect("deep nesting must be rejected");
        assert!(
            matches!(error, Error::UpstreamChanged),
            "unexpected error for {} bytes",
            html.len()
        );
    }
    // Shallow enough for the pre-scan but past the exact cap.
    for html in [nested(100), format!("{}x", "<table><tr><td>".repeat(20))] {
        let error = article_descriptors(&html, &base)
            .err()
            .expect("over the cap");
        assert!(matches!(error, Error::UpstreamChanged));
    }

    // Exactly at the depth cap still converts; one more level is rejected.
    // Document(0) > html(1) > 62 divs > text(64).
    let (_, content) = article_descriptors(&nested(62), &base).expect("at the cap");
    assert!(content.as_deref().is_some_and(|text| text.contains('x')));
    assert!(matches!(
        article_descriptors(&nested(63), &base)
            .err()
            .expect("past the cap"),
        Error::UpstreamChanged
    ));
}

#[test]
fn thread_null_is_routed_as_an_article() {
    assert!(is_micro_post(&data(MICRO_FIXTURE)));
    assert!(!is_micro_post(&data(ARTICLE_FIXTURE)));

    // `"thread": null` on an article must not be mistaken for a micro post.
    let payload: Value = serde_json::from_slice(THREAD_NULL_FIXTURE).unwrap();
    let data = payload.get("data").unwrap();
    assert!(!is_micro_post(data));
    let html = data.get("content").and_then(Value::as_str).unwrap();
    let (descriptors, _) =
        article_descriptors(html, &Url::parse(ARTICLE_URL).unwrap()).expect("descriptors");
    assert_eq!(descriptors.len(), 1);
}

#[test]
fn short_links_landing_off_content_are_unsupported_urls() {
    for raw in [
        "https://www.toutiao.com/",
        "https://www.toutiao.com/c/user/123",
        // A short link that lands on another short link never became content.
        "https://www.toutiao.com/is/AbC123",
    ] {
        let url = Url::parse(raw).expect("test URL must parse");
        assert!(
            matches!(short_link_target(&url), Err(Error::UnsupportedUrl)),
            "expected an unsupported-link error for {raw}"
        );
    }
    assert!(matches!(
        short_link_target(&Url::parse(ARTICLE_URL).unwrap()),
        Ok(ShareTarget::Content { .. })
    ));
}

#[test]
fn parses_text_only_articles_as_rich_text() {
    let data = data(TEXT_ONLY_FIXTURE);
    let html = data.get("content").and_then(Value::as_str).unwrap();
    let base = Url::parse(ARTICLE_URL).unwrap();
    let (_, content) = article_descriptors(html, &base).expect("descriptors");
    let post = build_article_post(&data, Vec::new(), content, ARTICLE_ID.to_owned())
        .expect("text-only article should resolve");
    assert_eq!(post.kind, ContentKind::RichText);
    assert!(post.media.is_empty());
    assert_eq!(post.title.as_deref(), Some("沒有媒體"));
}

#[test]
fn redirects_stay_on_reviewed_toutiao_hosts() {
    let upgraded =
        validate_redirect(Url::parse("http://m.toutiao.com/article/7714217577257386559").unwrap())
            .expect("same-host HTTP redirect is upgraded");
    assert_eq!(
        upgraded.as_str(),
        "https://m.toutiao.com/article/7714217577257386559"
    );

    for raw in [
        "https://apps.apple.com/app/id1",
        "https://www.toutiao.com.evil.test/article/7714217577257386559",
        "http://unreviewed.example.com/article/1",
    ] {
        assert!(
            validate_redirect(Url::parse(raw).unwrap()).is_err(),
            "expected redirect rejection for {raw}"
        );
    }
}

#[test]
fn resolver_debug_does_not_expose_tokens() {
    let resolver = ToutiaoResolver::new().expect("resolver");
    let debug = format!("{resolver:?}");
    assert!(!debug.contains("GetPlayInfoToken"));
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
