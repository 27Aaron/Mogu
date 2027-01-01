use prism::platforms::wechat_channels::{link, parse};
use prism::{Error, MediaKind, PlatformId, PostKind};
use url::Url;

const RAW_URL: &str = "https://weixin.qq.com/sph/AsY73ArUoY";

fn meta() -> parse::PlayableInfo {
    parse::parse_yuanbao_result(include_bytes!("fixtures/wechat_channels/parse_result.json"))
        .unwrap()
}

#[test]
fn parses_yuanbao_result_and_playable_url() {
    let info = meta();
    assert!(
        info.playable_url
            .starts_with("https://channels.weixin.qq.com/finder-preview/pages/feed?")
    );
    assert_eq!(info.desc, "元宝返回的标题");
    assert_eq!(info.author.as_deref(), Some("元宝作者"));
    assert_eq!(
        info.cover_url.as_deref(),
        Some("https://finder.video.qq.com/251/20304/stodownload?encfilekey=meta-cover")
    );

    let (token, export_id) = parse::parse_playable_url(&info.playable_url).unwrap();
    assert_eq!(token, "tok+abc=");
    assert_eq!(export_id, "export/test-eid");
}

#[test]
fn reports_yuanbao_errors() {
    let err = parse::parse_yuanbao_result(include_bytes!(
        "fixtures/wechat_channels/parse_result_login.json"
    ))
    .unwrap_err();
    assert!(matches!(err, Error::LoginRequired));

    let err = parse::parse_yuanbao_result(include_bytes!(
        "fixtures/wechat_channels/parse_result_error.json"
    ))
    .unwrap_err();
    assert!(matches!(err, Error::ContentUnavailable(message) if message == "参数错误"));

    let err = parse::parse_yuanbao_result(include_bytes!(
        "fixtures/wechat_channels/parse_result_missing.json"
    ))
    .unwrap_err();
    assert!(matches!(err, Error::ContentUnavailable(message) if message == "视频不存在或已删除"));

    let err = parse::parse_yuanbao_result(b"<html>oops</html>").unwrap_err();
    assert!(matches!(err, Error::UpstreamChanged));
}

#[test]
fn parses_feed_info_into_video_post() {
    let raw = link::extract(RAW_URL).unwrap();
    let post = parse::parse_feed_info(
        include_bytes!("fixtures/wechat_channels/feed_info.json"),
        &raw,
        "AsY73ArUoY",
        &meta(),
    )
    .unwrap();

    assert_eq!(post.platform, PlatformId::WechatChannels);
    assert_eq!(post.kind, PostKind::Video);
    assert_eq!(post.id, "AsY73ArUoY");
    assert_eq!(post.title, "第一行标题");
    assert_eq!(post.content, "第一行标题\n第二行说明");
    assert_eq!(post.author.as_deref(), Some("肯德基"));
    assert_eq!(post.raw_url, raw.as_str());
    assert_eq!(post.media.len(), 1);

    let media = &post.media[0];
    assert_eq!(media.kind, MediaKind::Video);
    assert_eq!(
        media.url,
        "https://finder.video.qq.com/251/20302/stodownload?encfilekey=h264&token=v1"
    );
    assert_eq!(
        media.backup_urls,
        vec![
            "https://finder.video.qq.com/251/20302/stodownload?encfilekey=video&token=v2"
                .to_owned(),
            "https://finder.video.qq.com/251/20302/stodownload?encfilekey=h265&token=v3".to_owned(),
        ]
    );
    assert_eq!(
        media.thumb_url.as_deref(),
        Some("https://finder.video.qq.com/251/20304/stodownload?encfilekey=cover")
    );
    assert_eq!((media.width, media.height, media.duration), (0, 0, None));
}

#[test]
fn falls_back_to_yuanbao_metadata() {
    let raw = link::extract(RAW_URL).unwrap();
    let post = parse::parse_feed_info(
        include_bytes!("fixtures/wechat_channels/feed_info_fallback.json"),
        &raw,
        "AsY73ArUoY",
        &meta(),
    )
    .unwrap();

    assert_eq!(post.content, "元宝返回的标题");
    assert_eq!(post.author.as_deref(), Some("元宝作者"));
    assert_eq!(post.media.len(), 1);
    assert_eq!(
        post.media[0].url,
        "https://finder.video.qq.com/251/20302/stodownload?encfilekey=video"
    );
    assert!(post.media[0].backup_urls.is_empty());
    assert_eq!(
        post.media[0].thumb_url.as_deref(),
        Some("https://finder.video.qq.com/251/20304/stodownload?encfilekey=meta-cover")
    );
}

#[test]
fn reports_feed_errors_and_missing_media() {
    let raw = link::extract(RAW_URL).unwrap();
    let err = parse::parse_feed_info(
        include_bytes!("fixtures/wechat_channels/feed_info_unavailable.json"),
        &raw,
        "AsY73ArUoY",
        &meta(),
    )
    .unwrap_err();
    assert!(matches!(err, Error::ContentUnavailable(message) if message == "此内容 暂时无法&播放"));

    let err = parse::parse_feed_info(
        include_bytes!("fixtures/wechat_channels/feed_info_error.json"),
        &raw,
        "AsY73ArUoY",
        &meta(),
    )
    .unwrap_err();
    assert!(matches!(err, Error::ContentUnavailable(message) if message == "内容不存在"));

    let err = parse::parse_feed_info(
        include_bytes!("fixtures/wechat_channels/feed_info_no_video.json"),
        &raw,
        "AsY73ArUoY",
        &meta(),
    )
    .unwrap_err();
    assert!(matches!(err, Error::MediaUnavailable));

    let err = parse::parse_feed_info(
        include_bytes!("fixtures/wechat_channels/feed_info_unreviewed.json"),
        &raw,
        "AsY73ArUoY",
        &meta(),
    )
    .unwrap_err();
    assert!(matches!(err, Error::MediaUnavailable));

    let err = parse::parse_feed_info(b"not json", &raw, "AsY73ArUoY", &meta()).unwrap_err();
    assert!(matches!(err, Error::UpstreamChanged));
}

#[test]
fn normalizes_supported_links() {
    let cases = [
        (
            "https://weixin.qq.com/sph/AsY73ArUoY",
            "https://weixin.qq.com/sph/AsY73ArUoY",
        ),
        (
            "https://channels.weixin.qq.com/finder-preview/pages/sph?id=AsY73ArUoY",
            "https://weixin.qq.com/sph/AsY73ArUoY",
        ),
    ];
    for (input, expected) in cases {
        let url = link::extract(input).unwrap();
        assert_eq!(url, Url::parse(expected).unwrap(), "{input}");
    }
}
