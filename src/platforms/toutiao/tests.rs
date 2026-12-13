use reqwest::StatusCode;
use serde_json::Value;
use url::Url;

use super::{
    ToutiaoResolver,
    parse::{
        article_descriptors, build_article_post, build_micro_post, build_video_post, image_item,
        video_item,
    },
    resolver::{map_status, validate_redirect},
    share::{ShareTarget, extract_share_url, normalize_share_url},
    vod::{PlayInfo, decode_play_info_token, map_vod_error, select_best},
};
use crate::{
    Error, PlatformId,
    model::{ContentKind, MediaItem},
};

const ARTICLE_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/article.json");
const MICRO_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/micro_post.json");
const VIDEO_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/video_post.json");
const VOD_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/vod.json");
const VOD_ERROR_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/vod_error.json");
const TEXT_ONLY_FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/toutiao/text_only.json");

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

fn play_info() -> PlayInfo {
    PlayInfo {
        url: Url::parse("https://v26-cha.toutiaovod.com/best.mp4").unwrap(),
        width: Some(1920),
        height: Some(1080),
        size: Some(300),
    }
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
    assert!(
        content.contains("![图片](https://p3-sign.toutiaoimg.com/img/one.jpg)"),
        "content: {content}"
    );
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

    let vod: Value = serde_json::from_slice(VOD_FIXTURE).unwrap();
    let play_infos = vod
        .get("Result")
        .and_then(|result| result.get("Data"))
        .and_then(|data| data.get("PlayInfoList"))
        .and_then(Value::as_array)
        .unwrap();
    let best = select_best(play_infos).expect("best play info");
    assert_eq!(
        best.get("MainPlayUrl").and_then(Value::as_str),
        Some("https://v26-cha.toutiaovod.com/best.mp4")
    );

    let error: Value = serde_json::from_slice(VOD_ERROR_FIXTURE).unwrap();
    let error = error
        .get("ResponseMetadata")
        .and_then(|metadata| metadata.get("Error"))
        .unwrap();
    assert!(matches!(map_vod_error(error), Error::NotFound));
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
        content.contains("![图片](https://p3-sign.toutiaoimg.com/img/a.jpg)"),
        "content: {content}"
    );
    assert!(
        content.contains("![图片](https://p9-sign.toutiaoimg.com/img/b.jpg)"),
        "content: {content}"
    );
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
fn returns_media_unavailable_for_text_only_articles() {
    let data = data(TEXT_ONLY_FIXTURE);
    let html = data.get("content").and_then(Value::as_str).unwrap();
    let base = Url::parse(ARTICLE_URL).unwrap();
    let (_, content) = article_descriptors(html, &base).expect("descriptors");
    let error = build_article_post(&data, Vec::new(), content, ARTICLE_ID.to_owned())
        .expect_err("text-only article has no media");
    assert!(matches!(error, Error::MediaUnavailable));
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
