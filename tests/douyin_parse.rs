use prism::{Error, MediaKind, PostKind, platforms::douyin::parse::parse_share_page};

#[test]
fn parses_video_share_page() {
    let html = include_str!("fixtures/douyin/video.html");
    let post = parse_share_page(html, "7615533976798727464").unwrap();

    assert_eq!(post.kind, PostKind::Video);
    assert_eq!(post.id, "7615533976798727464");
    assert_eq!(post.title, "挑战自制乐高车跨越狭窄桥梁 #乐高 #diy");
    assert_eq!(post.content, "挑战自制乐高车跨越狭窄桥梁 #乐高  #diy");
    assert_eq!(post.author.as_deref(), Some("BEC乐高实验"));
    assert_eq!(
        post.raw_url,
        "https://www.douyin.com/video/7615533976798727464"
    );
    assert_eq!(post.media.len(), 1);

    let media = &post.media[0];
    assert_eq!(media.kind, MediaKind::Video);
    assert_eq!(
        media.url,
        "https://api.amemv.com/aweme/v1/play/?video_id=v0d00fg10000d6nstvvog65v8tcarnug&ratio=default&line=0"
    );
    assert_eq!(
        media.backup_urls,
        vec![
            "https://api.amemv.com/aweme/v1/play/?video_id=v0d00fg10000d6nstvvog65v8tcarnug&ratio=1080p&line=0".to_owned(),
            "https://api.amemv.com/aweme/v1/play/?video_id=v0d00fg10000d6nstvvog65v8tcarnug&ratio=720p&line=0".to_owned(),
            "https://api.amemv.com/aweme/v1/play/?video_id=v0d00fg10000d6nstvvog65v8tcarnug&ratio=540p&line=0".to_owned(),
            "https://api.amemv.com/aweme/v1/play/?video_id=v0d00fg10000d6nstvvog65v8tcarnug&ratio=480p&line=0".to_owned(),
            "https://www.iesdouyin.com/aweme/v1/play/?video_id=v0d00fg10000d6nstvvog65v8tcarnug&ratio=1080p&line=0".to_owned(),
        ]
    );
    assert_eq!(media.width, 3840);
    assert_eq!(media.height, 2160);
    assert_eq!(media.duration, Some(154.576));
    assert_eq!(
        media.thumb_url.as_deref(),
        Some("https://p11-sign.douyinpic.com/cover.jpeg")
    );
}

#[test]
fn parses_multi_image_note_and_live_photo() {
    let html = include_str!("fixtures/douyin/note_multi.html");
    let post = parse_share_page(html, "7189938284573887799").unwrap();

    assert_eq!(post.kind, PostKind::Image);
    assert_eq!(post.id, "7189938284573887799");
    assert_eq!(post.title, "Procreate 漫画头发画法");
    assert_eq!(post.content, "Procreate 漫画头发画法\n第二行说明");
    assert_eq!(post.author.as_deref(), Some("阿水在画画"));
    assert_eq!(
        post.raw_url,
        "https://www.douyin.com/note/7189938284573887799"
    );
    assert_eq!(post.media.len(), 3);

    assert_eq!(post.media[0].kind, MediaKind::Image);
    assert_eq!(post.media[0].url, "https://p26-sign.douyinpic.com/a.jpeg");
    assert_eq!(
        post.media[0].backup_urls,
        vec!["https://p26-sign.douyinpic.com/a.webp".to_owned()]
    );
    assert_eq!(post.media[0].width, 1438);
    assert_eq!(post.media[0].height, 2042);

    assert_eq!(post.media[1].kind, MediaKind::LivePhoto);
    assert_eq!(post.media[1].url, "https://p26-sign.douyinpic.com/b.jpeg");
    assert_eq!(
        post.media[1].video_url.as_deref(),
        Some("https://api.amemv.com/aweme/v1/play/?video_id=livevideo123&ratio=default&line=0")
    );
    assert_eq!(
        post.media[1].thumb_url.as_deref(),
        Some("https://p11-sign.douyinpic.com/b-cover.jpeg")
    );
    assert_eq!(post.media[1].duration, Some(3.0));
    assert_eq!(post.media[1].width, 1080);
    assert_eq!(post.media[1].height, 1440);

    assert_eq!(post.media[2].kind, MediaKind::Image);
    assert_eq!(post.media[2].url, "https://p26-sign.douyinpic.com/c.jpeg");
    assert_eq!(
        post.media[2].backup_urls,
        vec!["https://p26-sign.douyinpic.com/c.webp".to_owned()]
    );
    assert_eq!(post.media[2].width, 800);
    assert_eq!(post.media[2].height, 600);
}

#[test]
fn parses_image_post_info_structure() {
    let html = include_str!("fixtures/douyin/image_post_info.html");
    let post = parse_share_page(html, "7189938284573887800").unwrap();

    assert_eq!(post.kind, PostKind::Image);
    assert_eq!(post.media.len(), 2);
    assert_eq!(post.media[0].url, "https://p26-sign.douyinpic.com/d.jpeg");
    assert_eq!(
        post.media[0].backup_urls,
        vec!["https://p26-sign.douyinpic.com/d.webp".to_owned()]
    );
    assert_eq!(post.media[0].width, 1200);
    assert_eq!(post.media[0].height, 1600);
    assert_eq!(post.media[1].url, "https://p26-sign.douyinpic.com/e.jpeg");
}

#[test]
fn reports_filtered_and_missing_content() {
    let html = include_str!("fixtures/douyin/filtered.html");
    let error = parse_share_page(html, "7615533976798727464").unwrap_err();
    assert!(
        matches!(error, Error::ContentUnavailable(message) if message.contains("risk_control") && message.contains("作品已下架"))
    );

    let html = include_str!("fixtures/douyin/status_error.html");
    let error = parse_share_page(html, "7615533976798727464").unwrap_err();
    assert!(
        matches!(error, Error::ContentUnavailable(message) if message.contains("status_code=1"))
    );

    let html = include_str!("fixtures/douyin/empty.html");
    let error = parse_share_page(html, "7615533976798727464").unwrap_err();
    assert!(matches!(error, Error::NotFound));
}

#[test]
fn reports_invalid_and_unreviewed_pages() {
    let error = parse_share_page("<html>no data</html>", "7615533976798727464").unwrap_err();
    assert!(matches!(error, Error::UpstreamChanged));

    let html = include_str!("fixtures/douyin/unreviewed_image.html");
    let error = parse_share_page(html, "7615533976798727464").unwrap_err();
    assert!(matches!(error, Error::MediaUnavailable));
}
