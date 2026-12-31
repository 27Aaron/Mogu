use prism::{MediaKind, PlatformId, PostKind, Prism, platforms::ParseRequest};

struct LiveCase {
    url: &'static str,
    kind: PostKind,
    media_count: usize,
}

/// 测试链接均来自 https://weibo.com/u/2247657845
const LIVE_CASES: &[LiveCase] = &[
    LiveCase {
        url: "https://weibo.com/2247657845/Pm3fIz5JV",
        kind: PostKind::Text,
        media_count: 0,
    },
    LiveCase {
        url: "https://weibo.com/2247657845/QpZxznQPp",
        kind: PostKind::Image,
        media_count: 1,
    },
    LiveCase {
        url: "https://weibo.com/2247657845/RxXcJu4Fb",
        kind: PostKind::Image,
        media_count: 6,
    },
    LiveCase {
        url: "https://weibo.com/detail/5380924097167769",
        kind: PostKind::Image,
        media_count: 6,
    },
    LiveCase {
        url: "https://m.weibo.cn/status/RxXcJu4Fb",
        kind: PostKind::Image,
        media_count: 6,
    },
    LiveCase {
        url: "https://weibo.com/2247657845/Ry1Fm7hzI",
        kind: PostKind::Video,
        media_count: 1,
    },
    LiveCase {
        url: "https://weibo.com/tv/show/1034:5380919452958736",
        kind: PostKind::Video,
        media_count: 1,
    },
    LiveCase {
        url: "https://video.weibo.com/show?fid=1034:5380919452958736",
        kind: PostKind::Video,
        media_count: 1,
    },
    LiveCase {
        url: "https://weibo.com/2247657845/RxzPN78RO",
        kind: PostKind::Mixed,
        media_count: 6,
    },
    LiveCase {
        url: "https://weibo.com/2247657845/N0sbXoPXb",
        kind: PostKind::Image,
        media_count: 1,
    },
    LiveCase {
        url: "https://weibo.com/2247657845/RnzcluMZ4",
        kind: PostKind::Image,
        media_count: 5,
    },
    LiveCase {
        url: "https://weibo.com/2247657845/Pv8d654aE",
        kind: PostKind::Image,
        media_count: 1,
    },
    LiveCase {
        url: "https://weibo.com/2247657845/PwdVL4xto",
        kind: PostKind::Video,
        media_count: 1,
    },
    LiveCase {
        url: "https://weibo.com/2247657845/Rn5Nmvq62",
        kind: PostKind::Image,
        media_count: 4,
    },
];

#[tokio::test]
#[ignore = "requires network access to weibo.com"]
async fn resolves_live_weibo_posts() {
    let prism = Prism::new();
    for case in LIVE_CASES {
        let post = prism
            .parse(case.url, &ParseRequest::default())
            .await
            .unwrap_or_else(|error| panic!("{} 解析失败: {error}", case.url));

        assert_eq!(post.platform, PlatformId::Weibo, "{}", case.url);
        assert_eq!(post.kind, case.kind, "{}", case.url);
        assert_eq!(
            post.media.len(),
            case.media_count,
            "{} 媒体数量不符",
            case.url
        );
        for item in &post.media {
            assert!(item.url.starts_with("https://"), "{}", case.url);
            if let Some(video_url) = &item.video_url {
                assert!(video_url.starts_with("https://"), "{}", case.url);
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires network access to weibo.com"]
async fn resolves_live_photo_and_retweet_details() {
    let prism = Prism::new();

    let live_photo = prism
        .parse(
            "https://weibo.com/2247657845/N0sbXoPXb",
            &ParseRequest::default(),
        )
        .await
        .expect("live photo post should parse");
    assert_eq!(live_photo.media.len(), 1);
    assert_eq!(live_photo.media[0].kind, MediaKind::LivePhoto);
    assert!(
        live_photo.media[0]
            .video_url
            .as_deref()
            .is_some_and(|url| url.starts_with("https://"))
    );

    let retweet = prism
        .parse(
            "https://weibo.com/2247657845/Pv8d654aE",
            &ParseRequest::default(),
        )
        .await
        .expect("retweet post should parse");
    assert_eq!(retweet.kind, PostKind::Image);
    assert_eq!(retweet.media.len(), 1);
}
