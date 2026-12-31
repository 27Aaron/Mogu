use prism::{
    Error, MediaKind, PostKind,
    platforms::bilibili::parse::{build_video_post, parse_audio, parse_opus, parse_view},
};

#[test]
fn parses_video_metadata_and_pages() {
    let payload = include_str!("fixtures/bilibili/view_video.json");

    let first = parse_view(payload.as_bytes(), None).unwrap();
    assert_eq!(first.bvid, "BV1R6NFzXE1H");
    assert_eq!(first.cid, 111);
    assert_eq!(first.title, "测试视频标题");
    assert_eq!(first.content, "测试视频简介");
    assert_eq!(first.author.as_deref(), Some("测试UP主"));
    assert_eq!(
        first.thumb_url.as_deref(),
        Some("https://i1.hdslb.com/bfs/archive/cover.jpg")
    );
    assert_eq!(first.width, 1920);
    assert_eq!(first.height, 1080);
    assert_eq!(first.duration, 100.0);

    let second = parse_view(payload.as_bytes(), Some(2)).unwrap();
    assert_eq!(second.cid, 222);
    assert_eq!(second.width, 1280);
    assert_eq!(second.height, 720);
    assert_eq!(second.duration, 200.0);

    let fallback = parse_view(payload.as_bytes(), Some(99)).unwrap();
    assert_eq!(fallback.cid, 111);
    assert_eq!(fallback.duration, 100.0);
}

#[test]
fn builds_video_post_from_playurl() {
    let view = include_str!("fixtures/bilibili/view_video.json");
    let play = include_str!("fixtures/bilibili/playurl.json");
    let metadata = parse_view(view.as_bytes(), None).unwrap();
    let post = build_video_post(
        metadata,
        Some(play.as_bytes()),
        None,
        "https://www.bilibili.com/video/BV1R6NFzXE1H",
    )
    .unwrap();

    assert_eq!(post.kind, PostKind::Video);
    assert_eq!(post.id, "BV1R6NFzXE1H");
    assert_eq!(post.title, "测试视频标题");
    assert_eq!(post.content, "测试视频简介");
    assert_eq!(post.author.as_deref(), Some("测试UP主"));
    assert_eq!(post.raw_url, "https://www.bilibili.com/video/BV1R6NFzXE1H");
    assert_eq!(post.media.len(), 1);

    let media = &post.media[0];
    assert_eq!(media.kind, MediaKind::Video);
    assert_eq!(
        media.url,
        "https://upos-sz-estgoss.bilivideo.com/video.mp4?auth=1"
    );
    assert!(
        media
            .backup_urls
            .iter()
            .any(|url| url == "https://upos-sz-mirroralib.bilivideo.com/video.mp4?auth=1")
    );
    assert!(
        !media
            .backup_urls
            .iter()
            .any(|url| url.contains("evil.example.com"))
    );
    assert_eq!(media.duration, Some(100.0));
    assert_eq!(media.width, 1920);
    assert_eq!(media.height, 1080);
    assert_eq!(
        media.thumb_url.as_deref(),
        Some("https://i1.hdslb.com/bfs/archive/cover.jpg")
    );
}

#[test]
fn chooses_dash_when_higher_than_durl() {
    let view = include_str!("fixtures/bilibili/view_video.json");
    let durl = include_str!("fixtures/bilibili/playurl.json");
    let dash = include_str!("fixtures/bilibili/dash.json");
    let metadata = parse_view(view.as_bytes(), None).unwrap();
    let post = build_video_post(
        metadata,
        Some(durl.as_bytes()),
        Some(dash.as_bytes()),
        "https://www.bilibili.com/video/BV1R6NFzXE1H",
    )
    .unwrap();

    assert_eq!(post.kind, PostKind::Video);
    assert_eq!(post.media.len(), 1);
    let media = &post.media[0];
    assert_eq!(
        media.url,
        "https://upos-sz-estgoss.bilivideo.com/dash/4k-avc.m4s?auth=1"
    );
    assert!(
        media
            .backup_urls
            .iter()
            .any(|url| url.contains("mirrorcos.bilivideo.com"))
    );
    assert_eq!(
        media.audio_url.as_deref(),
        Some("https://upos-sz-estgoss.bilivideo.com/dash/audio-192.m4a?auth=1")
    );
    assert!(
        media
            .audio_backup_urls
            .iter()
            .any(|url| url.contains("mirrorcos.bilivideo.com/dash/audio-192.m4a"))
    );
    assert_eq!(media.width, 3840);
    assert_eq!(media.height, 2160);
    assert_eq!(media.duration, Some(300.0));
}

#[test]
fn keeps_durl_when_dash_is_lower_quality() {
    let view = include_str!("fixtures/bilibili/view_video.json");
    let durl = include_str!("fixtures/bilibili/playurl.json");
    let metadata = parse_view(view.as_bytes(), None).unwrap();
    let low_dash = br#"{"code":0,"data":{"dash":{"video":[{"id":32,"baseUrl":"https://upos-sz-estgoss.bilivideo.com/low.m4s","width":852,"height":480,"codecid":7,"bandwidth":300000}],"audio":[{"id":30216,"baseUrl":"https://upos-sz-estgoss.bilivideo.com/a.m4a","bandwidth":64000}]}}}"#;
    let post = build_video_post(
        metadata,
        Some(durl.as_bytes()),
        Some(low_dash),
        "https://www.bilibili.com/video/BV1R6NFzXE1H",
    )
    .unwrap();
    let media = &post.media[0];
    assert_eq!(
        media.url,
        "https://upos-sz-estgoss.bilivideo.com/video.mp4?auth=1"
    );
    assert!(media.audio_url.is_none());
}

#[test]
fn uses_dash_when_durl_is_absent() {
    let view = include_str!("fixtures/bilibili/view_video.json");
    let dash = include_str!("fixtures/bilibili/dash.json");
    let metadata = parse_view(view.as_bytes(), None).unwrap();
    let post = build_video_post(
        metadata,
        None,
        Some(dash.as_bytes()),
        "https://www.bilibili.com/video/BV1R6NFzXE1H",
    )
    .unwrap();
    assert!(post.media[0].audio_url.is_some());
    assert_eq!(post.media[0].height, 2160);
}

#[test]
fn reports_video_errors() {
    let payload = include_str!("fixtures/bilibili/view_not_found.json");
    let error = parse_view(payload.as_bytes(), None).unwrap_err();
    assert!(matches!(error, Error::NotFound));

    let view = include_str!("fixtures/bilibili/view_video.json");
    let metadata = parse_view(view.as_bytes(), None).unwrap();
    let play = include_str!("fixtures/bilibili/playurl_empty.json");
    let error = build_video_post(
        metadata,
        Some(play.as_bytes()),
        None,
        "https://www.bilibili.com/video/BV1R6NFzXE1H",
    )
    .unwrap_err();
    assert!(matches!(error, Error::MediaUnavailable));
}

#[test]
fn parses_opus_paragraphs_and_live_photo() {
    let payload = include_str!("fixtures/bilibili/opus.json");
    let post = parse_opus(payload.as_bytes(), "1283104301977174032").unwrap();

    assert_eq!(post.kind, PostKind::Image);
    assert_eq!(post.id, "1283104301977174032");
    assert_eq!(post.title, "图文标题");
    assert_eq!(post.content, "第一段 继续\n第二段");
    assert_eq!(post.author.as_deref(), Some("图文作者"));
    assert_eq!(
        post.raw_url,
        "https://www.bilibili.com/opus/1283104301977174032"
    );
    assert_eq!(post.media.len(), 2);

    assert_eq!(post.media[0].kind, MediaKind::Image);
    assert_eq!(
        post.media[0].url,
        "https://i0.hdslb.com/bfs/new_dyn/one.jpg"
    );
    assert_eq!(post.media[0].width, 1000);
    assert_eq!(post.media[0].height, 1394);

    assert_eq!(post.media[1].kind, MediaKind::LivePhoto);
    assert_eq!(
        post.media[1].url,
        "https://i1.hdslb.com/bfs/new_dyn/two.jpg"
    );
    assert_eq!(
        post.media[1].video_url.as_deref(),
        Some("https://upos-sz-mirrorhw.bilivideo.com/live.mp4")
    );
    assert_eq!(post.media[1].width, 800);
    assert_eq!(post.media[1].height, 600);
}

#[test]
fn parses_legacy_dynamic_structure() {
    let payload = include_str!("fixtures/bilibili/opus_legacy.json");
    let post = parse_opus(payload.as_bytes(), "1283104301977174999").unwrap();

    assert_eq!(post.kind, PostKind::Image);
    assert_eq!(post.title, "旧版视频标题");
    assert_eq!(post.content, "转发文字内容");
    assert_eq!(post.author.as_deref(), Some("旧版作者"));
    assert_eq!(post.media.len(), 1);
    assert_eq!(
        post.media[0].url,
        "https://i0.hdslb.com/bfs/archive/old-cover.jpg"
    );
}

#[test]
fn reports_opus_errors() {
    let payload = include_str!("fixtures/bilibili/opus_unavailable.json");
    let error = parse_opus(payload.as_bytes(), "1283104301977174032").unwrap_err();
    assert!(matches!(error, Error::ContentUnavailable(message) if message.contains("动态不可见")));
}

#[test]
fn parses_audio_post() {
    let info = include_str!("fixtures/bilibili/audio_info.json");
    let url = include_str!("fixtures/bilibili/audio_url.json");
    let post = parse_audio(info.as_bytes(), url.as_bytes(), "2854883").unwrap();

    assert_eq!(post.kind, PostKind::Music);
    assert_eq!(post.id, "2854883");
    assert_eq!(post.title, "残酷月光");
    assert_eq!(post.content, "歌曲简介");
    assert_eq!(post.author.as_deref(), Some("音乐作者"));
    assert_eq!(post.raw_url, "https://www.bilibili.com/audio/au2854883");
    assert_eq!(post.media.len(), 1);
    let media = &post.media[0];
    assert_eq!(media.kind, MediaKind::Audio);
    assert_eq!(
        media.url,
        "https://upos-sz-mirrorcos.bilivideo.com/audio.m4a?auth=1"
    );
    assert!(
        media
            .backup_urls
            .iter()
            .any(|url| url == "https://upos-hz-mirrorakam.akamaized.net/audio.m4a?auth=2")
    );
    assert!(
        media
            .backup_urls
            .iter()
            .any(|url| url == "https://upos-sz-mirrorhw.bilivideo.com/audio.m4a?auth=1")
    );
    assert!(
        !media
            .backup_urls
            .iter()
            .any(|url| url.contains("evil.example.com"))
    );
    assert_eq!(
        media.thumb_url.as_deref(),
        Some("https://i0.hdslb.com/bfs/music/cover.jpg")
    );
    assert_eq!(media.duration, Some(200.0));
}

#[test]
fn reports_missing_audio() {
    let info = include_str!("fixtures/bilibili/audio_missing.json");
    let url = include_str!("fixtures/bilibili/audio_url.json");
    let error = parse_audio(info.as_bytes(), url.as_bytes(), "2854883").unwrap_err();
    assert!(matches!(error, Error::ContentUnavailable(message) if message.contains("音乐")));
}
