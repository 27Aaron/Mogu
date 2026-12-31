use prism::{Error, MediaKind, PostKind, platforms::twitter::parse::parse_tweet};
use url::Url;

fn tweet_url(id: &str) -> Url {
    Url::parse(&format!("https://x.com/NASA/status/{id}")).unwrap()
}

#[test]
fn parses_text_only_tweet() {
    let payload = include_str!("fixtures/twitter/text.json");
    let post = parse_tweet(
        payload.as_bytes(),
        &tweet_url("2137866262650687852"),
        "2137866262650687852",
    )
    .unwrap();

    assert_eq!(post.kind, PostKind::Text);
    assert!(post.media.is_empty());
    assert_eq!(post.author.as_deref(), Some("NASA (@NASA)"));
    assert_eq!(
        post.content,
        "LIVE: Watch @astro_anil and @Astro_Kutryk go on a spacewalk. https://x.com/i/broadcasts/2WXdApvVgOEQlK"
    );
    assert!(post.title.starts_with("LIVE: Watch @astro_anil"));
}

#[test]
fn parses_photo_tweet() {
    let payload = include_str!("fixtures/twitter/photo.json");
    let post = parse_tweet(
        payload.as_bytes(),
        &tweet_url("2138009661886365950"),
        "2138009661886365950",
    )
    .unwrap();

    assert_eq!(post.kind, PostKind::Image);
    assert_eq!(post.title, "Shine bright, baby stars. 🌟");
    assert_eq!(
        post.content,
        "Shine bright, baby stars. 🌟\n\nStar cluster & friends"
    );
    assert_eq!(post.media.len(), 1);
    let media = &post.media[0];
    assert_eq!(media.kind, MediaKind::Image);
    assert_eq!(
        media.url,
        "https://pbs.twimg.com/media/HautwNzWEAEtHnG.jpg?name=orig"
    );
    assert_eq!(
        media.thumb_url.as_deref(),
        Some("https://pbs.twimg.com/media/HautwNzWEAEtHnG.jpg?name=small")
    );
    assert_eq!(media.width, 2016);
    assert_eq!(media.height, 1323);
}

#[test]
fn parses_note_tweet_with_multiple_photos() {
    let payload = include_str!("fixtures/twitter/note_multi_photo.json");
    let post = parse_tweet(
        payload.as_bytes(),
        &tweet_url("2139000000000000001"),
        "2139000000000000001",
    )
    .unwrap();

    assert_eq!(post.kind, PostKind::Image);
    assert_eq!(post.title, "Long update title");
    assert_eq!(
        post.content,
        "Long update title\n\nFull long tweet body https://www.nasa.gov/news"
    );
    assert_eq!(post.media.len(), 2);
    assert_eq!(
        post.media[0].url,
        "https://pbs.twimg.com/media/First.jpg?name=orig"
    );
    assert_eq!(
        post.media[1].url,
        "https://pbs.twimg.com/media/Second.jpg?name=orig"
    );
    assert_eq!(post.media[0].width, 1000);
    assert_eq!(post.media[1].height, 600);
}

#[test]
fn parses_video_tweet_with_best_variant() {
    let payload = include_str!("fixtures/twitter/video.json");
    let post = parse_tweet(
        payload.as_bytes(),
        &tweet_url("2138297002676863173"),
        "2138297002676863173",
    )
    .unwrap();

    assert_eq!(post.kind, PostKind::Video);
    assert_eq!(
        post.content,
        "This year was big for exploration.\n\nSee what we have planned"
    );
    assert_eq!(post.media.len(), 1);
    let media = &post.media[0];
    assert_eq!(media.kind, MediaKind::Video);
    assert_eq!(
        media.url,
        "https://video.twimg.com/amplify_video/2138296919491219456/vid/avc1/1920x1080/Bl71tgNabyJHaVy5.mp4?tag=16"
    );
    assert_eq!(
        media.backup_urls,
        vec![
            "https://video.twimg.com/amplify_video/2138296919491219456/vid/avc1/1280x720/rXbJkL4fQf7pEh0E.mp4?tag=16".to_owned(),
            "https://video.twimg.com/amplify_video/2138296919491219456/vid/avc1/640x360/wGBQxb9YDJNgCWVO.mp4?tag=16".to_owned(),
        ]
    );
    assert_eq!(media.duration, Some(91.724));
    assert_eq!(
        media.thumb_url.as_deref(),
        Some("https://pbs.twimg.com/media/HazBymEWcAAnxqi.png?name=medium")
    );
    assert_eq!(media.width, 720);
    assert_eq!(media.height, 405);
}

#[test]
fn parses_animated_gif() {
    let payload = include_str!("fixtures/twitter/gif.json");
    let post = parse_tweet(
        payload.as_bytes(),
        &tweet_url("2139000000000000002"),
        "2139000000000000002",
    )
    .unwrap();

    assert_eq!(post.kind, PostKind::Mixed);
    assert_eq!(post.content, "Animated NASA GIF");
    assert_eq!(post.media.len(), 1);
    let media = &post.media[0];
    assert_eq!(media.kind, MediaKind::Gif);
    assert_eq!(media.url, "https://video.twimg.com/tweet_video/GifHigh.mp4");
    assert_eq!(
        media.backup_urls,
        vec!["https://video.twimg.com/tweet_video/GifLow.mp4".to_owned()]
    );
    assert_eq!(media.width, 480);
    assert_eq!(media.height, 270);
}

#[test]
fn parses_mixed_media() {
    let payload = include_str!("fixtures/twitter/mixed_media.json");
    let post = parse_tweet(
        payload.as_bytes(),
        &tweet_url("2139000000000000003"),
        "2139000000000000003",
    )
    .unwrap();

    assert_eq!(post.kind, PostKind::Mixed);
    assert_eq!(post.content, "Photos and video together");
    assert_eq!(post.media.len(), 2);
    assert_eq!(post.media[0].kind, MediaKind::Image);
    assert_eq!(post.media[1].kind, MediaKind::Video);
    assert_eq!(post.media[1].url, "https://video.twimg.com/mixed/high.mp4");
    assert_eq!(
        post.media[1].backup_urls,
        vec!["https://video.twimg.com/mixed/low.mp4".to_owned()]
    );
    assert_eq!(post.media[1].duration, Some(12.0));
}

#[test]
fn falls_back_to_retweeted_media() {
    let payload = include_str!("fixtures/twitter/retweet.json");
    let post = parse_tweet(
        payload.as_bytes(),
        &tweet_url("2139000000000000004"),
        "2139000000000000004",
    )
    .unwrap();

    assert_eq!(post.kind, PostKind::Image);
    assert_eq!(post.content, "RT @NASA: Original post content");
    assert_eq!(post.media.len(), 1);
    assert_eq!(
        post.media[0].url,
        "https://pbs.twimg.com/media/Retweeted.jpg?name=orig"
    );
}

#[test]
fn parses_visibility_wrapper() {
    let payload = include_str!("fixtures/twitter/visibility_wrapper.json");
    let post = parse_tweet(
        payload.as_bytes(),
        &tweet_url("2139000000000000005"),
        "2139000000000000005",
    )
    .unwrap();

    assert_eq!(post.kind, PostKind::Image);
    assert_eq!(post.content, "Wrapped visibility result");
    assert_eq!(post.author.as_deref(), Some("NASA (@NASA)"));
    assert_eq!(
        post.media[0].url,
        "https://pbs.twimg.com/media/Visible.jpg?name=orig"
    );
}

#[test]
fn skips_unreviewed_media_host() {
    let payload = include_str!("fixtures/twitter/unreviewed.json");
    let post = parse_tweet(
        payload.as_bytes(),
        &tweet_url("2139000000000000006"),
        "2139000000000000006",
    )
    .unwrap();

    assert_eq!(post.kind, PostKind::Text);
    assert!(post.media.is_empty());
    assert_eq!(post.content, "Unreviewed media host");
}

#[test]
fn reports_unavailable_tweets() {
    let tombstone = include_str!("fixtures/twitter/tombstone.json");
    let error = parse_tweet(tombstone.as_bytes(), &tweet_url("1"), "1").unwrap_err();
    assert!(matches!(error, Error::ContentUnavailable(_)));

    let protected = include_str!("fixtures/twitter/protected.json");
    let error = parse_tweet(protected.as_bytes(), &tweet_url("1"), "1").unwrap_err();
    assert!(matches!(error, Error::ContentUnavailable(message) if message.contains("保护")));

    let suspended = br#"{"data":{"tweetResult":{"result":{"__typename":"TweetUnavailable","reason":"Suspended"}}}}"#;
    let error = parse_tweet(suspended, &tweet_url("1"), "1").unwrap_err();
    assert!(matches!(error, Error::ContentUnavailable(message) if message.contains("冻结")));
}

#[test]
fn reports_not_found_and_upstream_errors() {
    let error = parse_tweet(
        br#"{"data":{"tweetResult":{"result":null}}}"#,
        &tweet_url("1"),
        "1",
    )
    .unwrap_err();
    assert!(matches!(error, Error::NotFound));

    let error = parse_tweet(b"{}", &tweet_url("1"), "1").unwrap_err();
    assert!(matches!(error, Error::NotFound));

    let error = parse_tweet(
        br#"{"errors":[{"message":"Something went wrong"}]}"#,
        &tweet_url("1"),
        "1",
    )
    .unwrap_err();
    assert!(matches!(error, Error::UpstreamChanged));

    let error = parse_tweet(b"not json", &tweet_url("1"), "1").unwrap_err();
    assert!(matches!(error, Error::UpstreamChanged));
}
