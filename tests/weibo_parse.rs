use prism::{
    Error, MediaKind, PostKind,
    platforms::weibo::parse::{parse_status, parse_tv},
};
use url::Url;

fn status_url() -> Url {
    Url::parse("https://weibo.com/detail/RxXcJu4Fb").unwrap()
}

fn tv_url() -> Url {
    Url::parse("https://weibo.com/tv/show/1034:5380919452958736").unwrap()
}

#[test]
fn parses_ordered_images_gif_and_live_photo() {
    let payload = include_str!("fixtures/weibo/status_images.json");
    let post = parse_status(payload.as_bytes(), &status_url(), "RxXcJu4Fb").unwrap();

    assert_eq!(post.kind, PostKind::Mixed);
    assert_eq!(post.title, "第一行标题");
    assert_eq!(post.content, "第一行标题\n第二行正文");
    assert_eq!(post.author.as_deref(), Some("测试用户"));
    assert_eq!(post.media.len(), 3);

    assert_eq!(post.media[0].kind, MediaKind::LivePhoto);
    assert_eq!(post.media[0].url, "https://wx3.sinaimg.cn/large/three.jpg");
    assert_eq!(
        post.media[0].video_url.as_deref(),
        Some("https://f.video.weibocdn.com/live.mp4?auth=3")
    );
    assert_eq!(
        post.media[0].thumb_url.as_deref(),
        Some("https://wx3.sinaimg.cn/thumb/three.jpg")
    );

    assert_eq!(post.media[1].kind, MediaKind::Image);
    assert_eq!(post.media[1].url, "https://wx1.sinaimg.cn/large/one.jpg");
    assert_eq!(post.media[1].width, 800);
    assert_eq!(post.media[1].height, 600);

    assert_eq!(post.media[2].kind, MediaKind::Gif);
    assert_eq!(post.media[2].url, "https://g.us.sinaimg.cn/gif.mp4?auth=2");
    assert_eq!(
        post.media[2].thumb_url.as_deref(),
        Some("https://wx2.sinaimg.cn/thumb/two.jpg")
    );
}

#[test]
fn parses_page_video_with_backups() {
    let payload = include_str!("fixtures/weibo/status_video.json");
    let post = parse_status(payload.as_bytes(), &status_url(), "RxXcJu4Fb").unwrap();

    assert_eq!(post.kind, PostKind::Video);
    assert_eq!(post.title, "视频标题");
    assert_eq!(post.content, "视频标题\n视频正文");
    assert_eq!(post.media.len(), 1);

    let media = &post.media[0];
    assert_eq!(media.kind, MediaKind::Video);
    assert_eq!(media.url, "https://f.video.weibocdn.com/video.mp4?auth=1");
    assert_eq!(
        media.thumb_url.as_deref(),
        Some("https://wx4.sinaimg.cn/large/cover.jpg")
    );
    assert_eq!(media.width, 1280);
    assert_eq!(media.height, 720);
    assert_eq!(media.duration, Some(12.0));
    assert_eq!(
        media.backup_urls,
        vec![
            "https://f.video.weibocdn.com/fallback-hd.mp4".to_owned(),
            "https://f.video.weibocdn.com/fallback-sd.mp4".to_owned(),
        ]
    );
}

#[test]
fn parses_mixed_media_in_order() {
    let payload = include_str!("fixtures/weibo/status_mixed.json");
    let post = parse_status(payload.as_bytes(), &status_url(), "RxXcJu4Fb").unwrap();

    assert_eq!(post.kind, PostKind::Mixed);
    assert_eq!(post.media.len(), 3);
    assert_eq!(post.media[0].kind, MediaKind::Image);
    assert_eq!(post.media[0].url, "https://wx1.sinaimg.cn/large/a.jpg");
    assert_eq!(post.media[1].kind, MediaKind::Video);
    assert_eq!(
        post.media[1].url,
        "https://f.video.weibocdn.com/clip.mp4?auth=3"
    );
    assert_eq!(post.media[1].width, 640);
    assert_eq!(post.media[1].height, 360);
    assert_eq!(post.media[2].kind, MediaKind::Image);
    assert_eq!(post.media[2].url, "https://wx3.sinaimg.cn/large/b.jpg");
}

#[test]
fn falls_back_to_retweeted_media() {
    let payload = include_str!("fixtures/weibo/status_retweet.json");
    let post = parse_status(payload.as_bytes(), &status_url(), "RxXcJu4Fb").unwrap();

    assert_eq!(post.kind, PostKind::Image);
    assert_eq!(post.content, "转发内容");
    assert_eq!(post.author.as_deref(), Some("转发者"));
    assert_eq!(post.media.len(), 1);
    assert_eq!(
        post.media[0].url,
        "https://wx2.sinaimg.cn/large/retweet.jpg"
    );
}

#[test]
fn parses_text_only_post() {
    let payload = include_str!("fixtures/weibo/status_text_only.json");
    let post = parse_status(payload.as_bytes(), &status_url(), "RxXcJu4Fb").unwrap();

    assert_eq!(post.kind, PostKind::Text);
    assert!(post.media.is_empty());
    assert_eq!(post.content, "只有文字的微博");
    assert_eq!(post.author.as_deref(), Some("文字作者"));
}

#[test]
fn selects_highest_quality_playback_entry() {
    let payload = r#"{
        "ok": 1,
        "text_raw": "清晰度测试",
        "page_info": {
            "object_type": "video",
            "page_pic": "https://wx1.sinaimg.cn/large/cover.jpg",
            "media_info": {
                "playback_list": [
                    {
                        "play_info": {
                            "url": "https://f.video.weibocdn.com/low.mp4",
                            "width": 480,
                            "height": 854,
                            "bitrate": 500000
                        }
                    },
                    {
                        "play_info": {
                            "url": "https://f.video.weibocdn.com/cover.jpg",
                            "width": 180,
                            "height": 320
                        }
                    },
                    {
                        "play_info": {
                            "url": "https://f.video.weibocdn.com/high.mp4",
                            "width": 1440,
                            "height": 2560,
                            "bitrate": 3842929,
                            "duration": 84.5
                        }
                    }
                ]
            }
        }
    }"#;
    let post = parse_status(payload.as_bytes(), &status_url(), "RxXcJu4Fb").unwrap();
    assert_eq!(post.media.len(), 1);
    let media = &post.media[0];
    assert_eq!(media.url, "https://f.video.weibocdn.com/high.mp4");
    assert_eq!(media.width, 1440);
    assert_eq!(media.height, 2560);
    assert_eq!(
        media.backup_urls,
        vec!["https://f.video.weibocdn.com/low.mp4".to_owned()]
    );
}

#[test]
fn reports_deleted_post() {
    let payload = include_str!("fixtures/weibo/status_deleted.json");
    let error = parse_status(payload.as_bytes(), &status_url(), "RxXcJu4Fb").unwrap_err();
    assert!(matches!(error, Error::NotFound));
}

#[test]
fn reports_malformed_status_payload() {
    let error = parse_status(b"not json", &status_url(), "RxXcJu4Fb").unwrap_err();
    assert!(matches!(error, Error::UpstreamChanged));
    let error = parse_status(b"{}", &status_url(), "RxXcJu4Fb").unwrap_err();
    assert!(matches!(error, Error::UpstreamChanged));
}

#[test]
fn parses_tv_video() {
    let payload = include_str!("fixtures/weibo/tv_video.json");
    let post = parse_tv(payload.as_bytes(), &tv_url(), "1034:5380919452958736").unwrap();

    assert_eq!(post.kind, PostKind::Video);
    assert_eq!(post.title, "#话题# 影片标题");
    assert_eq!(post.content, "#话题# 影片标题");
    assert_eq!(post.author.as_deref(), Some("潇湘晨报"));
    assert_eq!(post.id, "1034:5380919452958736");
    assert_eq!(post.media.len(), 1);

    let media = &post.media[0];
    assert_eq!(media.kind, MediaKind::Video);
    assert_eq!(media.url, "https://f.video.weibocdn.com/tv-1080.mp4?auth=1");
    assert_eq!(
        media.backup_urls,
        vec!["https://f.video.weibocdn.com/tv-480.mp4".to_owned()]
    );
    assert_eq!(
        media.thumb_url.as_deref(),
        Some("https://wx2.sinaimg.cn/large/tv-cover.jpg")
    );
    assert_eq!(media.duration, Some(16.4));
}

#[test]
fn reports_bad_tv_response() {
    let payload = include_str!("fixtures/weibo/tv_bad_code.json");
    let error = parse_tv(payload.as_bytes(), &tv_url(), "1034:5380919452958736").unwrap_err();
    assert!(matches!(error, Error::NotFound));
}
