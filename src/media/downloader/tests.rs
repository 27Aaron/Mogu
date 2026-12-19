use std::{
    collections::HashSet,
    fs::OpenOptions,
    future::Future,
    path::Path,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use reqwest::StatusCode;
use tokio::sync::mpsc;
use url::Url;
use uuid::Uuid;

use super::http::{check_response_status, parse_content_range};
use super::ssrf::{is_forbidden_ip, normalize_allowed_hosts, validate_media_url};
use super::write::{
    PendingFile, acquire_path_claim, discard_stale_partials, effective_resume_offset,
    existing_media_file, extension_from_content_type, extension_from_url, looks_like_media_header,
    media_task_path, partial_task_path, path_with_better_extension, safe_file_stem, write_chunks,
};
// Only the Unix builds give these checks something to test.
#[cfg(unix)]
use super::write::{
    MIN_FREE_DISK_BYTES, claim_file_is_current, disk_space_is_sufficient, is_trusted_own_file,
};
use super::*;
use crate::{MediaSourceKind, VideoCodec};

fn allowed_hosts() -> HashSet<String> {
    normalize_allowed_hosts(["finder.video.qq.com"]).unwrap()
}

fn test_workspace() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("mogu-test-{}", Uuid::new_v4().hyphenated()))
}

#[test]
fn with_allowed_hosts_normalizes_and_exposes_the_set() {
    let downloader =
        MediaDownloader::with_allowed_hosts(test_workspace(), ["Example.COM", "cdn.example.org"])
            .unwrap();

    assert!(downloader.allowed_hosts().contains("example.com"));
    assert!(downloader.allowed_hosts().contains("cdn.example.org"));
    assert_eq!(downloader.allowed_hosts().len(), 2);
}

#[test]
fn with_allowed_hosts_rejects_empty_or_invalid_entries() {
    assert!(matches!(
        MediaDownloader::with_allowed_hosts(test_workspace(), std::iter::empty::<&str>()),
        Err(Error::Config(_))
    ));
    assert!(matches!(
        MediaDownloader::with_allowed_hosts(test_workspace(), [".bad", "ok.example"]),
        Err(Error::Config(_))
    ));
    assert!(matches!(
        MediaDownloader::with_allowed_hosts(test_workspace(), ["has space.example"]),
        Err(Error::Config(_))
    ));
    for invalid in [
        "-edge.example",
        "edge-.example",
        "a................................................................example",
    ] {
        assert!(matches!(
            MediaDownloader::with_allowed_hosts(test_workspace(), [invalid]),
            Err(Error::Config(_))
        ));
    }
}

#[test]
fn with_options_rejects_invalid_identity_headers() {
    let identity = DownloadRequestIdentity {
        user_agent: Some("valid\r\ninjected: value".to_owned()),
        ..DownloadRequestIdentity::default()
    };
    assert!(matches!(
        MediaDownloader::with_options(
            test_workspace(),
            ["media.example"],
            Duration::from_secs(1),
            identity,
        ),
        Err(Error::Config(_))
    ));
}

#[test]
fn host_allowlist_supports_suffix_rules() {
    let allowed = normalize_allowed_hosts([".douyinvod.com", "aweme.snssdk.com"]).unwrap();
    let ok = Url::parse("https://v3-web.douyinvod.com/path/video.mp4").unwrap();
    assert_eq!(
        validate_media_url(&ok, &allowed).unwrap(),
        "v3-web.douyinvod.com"
    );
    let exact = Url::parse("https://aweme.snssdk.com/aweme/v1/play/?video_id=x").unwrap();
    assert_eq!(
        validate_media_url(&exact, &allowed).unwrap(),
        "aweme.snssdk.com"
    );
    for raw in [
        "https://douyinvod.com/path",
        "https://evil-douyinvod.com/path",
        "https://example.com/path",
    ] {
        let url = Url::parse(raw).unwrap();
        assert!(validate_media_url(&url, &allowed).is_err(), "{raw}");
    }
}

#[tokio::test]
async fn retries_only_transient_download_failures() {
    let transient_attempts = AtomicUsize::new(0);
    let value = retry_transient_downloads(
        || {
            let attempt = transient_attempts.fetch_add(1, Ordering::SeqCst);
            async move {
                if attempt < 2 {
                    Err(Error::Network("temporary".into()))
                } else {
                    Ok(42_u8)
                }
            }
        },
        &[Duration::ZERO, Duration::ZERO],
    )
    .await
    .unwrap();
    assert_eq!(value, 42);
    assert_eq!(transient_attempts.load(Ordering::SeqCst), 3);

    let permanent_attempts = AtomicUsize::new(0);
    let error = retry_transient_downloads(
        || {
            permanent_attempts.fetch_add(1, Ordering::SeqCst);
            async { Err::<(), _>(Error::NotFound) }
        },
        &[Duration::ZERO, Duration::ZERO],
    )
    .await
    .unwrap_err();
    assert!(matches!(error, Error::NotFound));
    assert_eq!(permanent_attempts.load(Ordering::SeqCst), 1);

    let rate_limited_attempts = AtomicUsize::new(0);
    let error = retry_transient_downloads(
        || {
            rate_limited_attempts.fetch_add(1, Ordering::SeqCst);
            async { Err::<(), _>(Error::RateLimited) }
        },
        &[Duration::ZERO, Duration::ZERO],
    )
    .await
    .unwrap_err();
    assert!(matches!(error, Error::RateLimited));
    assert_eq!(rate_limited_attempts.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn cancelling_a_retry_backoff_returns_immediately() {
    let attempts = AtomicUsize::new(0);
    let retry_delays = [Duration::from_secs(60)];
    let retrying = retry_transient_downloads(
        || {
            attempts.fetch_add(1, Ordering::SeqCst);
            async { Err::<(), _>(Error::Network("temporary".into())) }
        },
        &retry_delays,
    );

    assert!(
        tokio::time::timeout(Duration::from_millis(20), retrying)
            .await
            .is_err()
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[test]
fn classifies_only_temporary_http_statuses_for_retry() {
    assert!(matches!(
        check_response_status(StatusCode::INTERNAL_SERVER_ERROR),
        Err(Error::Network(_))
    ));
    assert!(matches!(
        check_response_status(StatusCode::REQUEST_TIMEOUT),
        Err(Error::Network(_))
    ));
    assert!(matches!(
        check_response_status(StatusCode::TOO_MANY_REQUESTS),
        Err(Error::RateLimited)
    ));
    assert!(matches!(
        check_response_status(StatusCode::NOT_FOUND),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        check_response_status(StatusCode::BAD_REQUEST),
        Err(Error::Download(_))
    ));
}

#[test]
fn uses_a_canonical_hyphenated_uuid_for_temporary_video_names() {
    let path = media_task_path(
        test_workspace().as_path(),
        &Url::parse("https://cdn.example/v.mp4").unwrap(),
        None,
        0,
    );
    let file_name = path.file_name().unwrap().to_str().unwrap();
    let uuid = file_name.strip_suffix(".mp4").unwrap();

    assert_eq!(file_name.len(), 40);
    assert_eq!(uuid.as_bytes()[8], b'-');
    assert_eq!(uuid.as_bytes()[13], b'-');
    assert_eq!(uuid.as_bytes()[18], b'-');
    assert_eq!(uuid.as_bytes()[23], b'-');
    assert_eq!(
        Uuid::parse_str(uuid).unwrap().hyphenated().to_string(),
        uuid
    );
}

#[test]
fn media_task_path_uses_platform_stem_and_sequence() {
    let dir = test_workspace();
    let url = Url::parse("https://cdn.example/v.mp4").unwrap();
    let stem = "WeixinChannels_AzJ7CGPYWD";

    assert_eq!(
        media_task_path(dir.as_path(), &url, Some(stem), 0)
            .file_name()
            .unwrap()
            .to_str()
            .unwrap(),
        "WeixinChannels_AzJ7CGPYWD.mp4"
    );
    assert_eq!(
        media_task_path(dir.as_path(), &url, Some(stem), 1)
            .file_name()
            .unwrap()
            .to_str()
            .unwrap(),
        "WeixinChannels_AzJ7CGPYWD_1.mp4"
    );
}

#[tokio::test]
async fn path_claim_serializes_the_same_stem_and_sequence() {
    let dir = test_workspace();
    let first = acquire_path_claim(dir.as_path(), Some("WeixinChannels_demo"), 3)
        .await
        .unwrap()
        .expect("deterministic paths must acquire a claim");

    assert!(
        tokio::time::timeout(
            Duration::from_millis(30),
            acquire_path_claim(dir.as_path(), Some("WeixinChannels_demo"), 3),
        )
        .await
        .is_err()
    );
    assert!(
        tokio::time::timeout(
            Duration::from_secs(1),
            acquire_path_claim(dir.as_path(), Some("WeixinChannels_demo"), 4),
        )
        .await
        .unwrap()
        .unwrap()
        .is_some()
    );

    drop(first);
    #[cfg(unix)]
    assert!(!dir.join(".WeixinChannels_demo_3.mogu.lock").exists());
    assert!(
        tokio::time::timeout(
            Duration::from_secs(1),
            acquire_path_claim(dir.as_path(), Some("WeixinChannels_demo"), 3),
        )
        .await
        .unwrap()
        .unwrap()
        .is_some()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[tokio::test]
async fn stale_lock_files_are_removed_on_release() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    let lock_path = dir.join(".WeixinChannels_demo.mogu.lock");
    std::fs::write(&lock_path, b"").unwrap();

    let claim = acquire_path_claim(dir.as_path(), Some("WeixinChannels_demo"), 0)
        .await
        .unwrap()
        .expect("deterministic paths must acquire a claim");
    assert!(lock_path.is_file());
    drop(claim);
    assert!(!lock_path.exists());

    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[tokio::test]
async fn path_claim_rejects_symlink_lock_files() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("target");
    std::fs::write(&target, b"unchanged").unwrap();
    std::os::unix::fs::symlink(&target, dir.join(".WeixinChannels_demo.mogu.lock")).unwrap();

    assert!(matches!(
        acquire_path_claim(dir.as_path(), Some("WeixinChannels_demo"), 0).await,
        Err(Error::Storage { .. })
    ));
    assert_eq!(std::fs::read(&target).unwrap(), b"unchanged");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[tokio::test]
async fn path_claim_rejects_hard_linked_lock_files() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("target");
    std::fs::write(&target, b"unchanged").unwrap();
    std::fs::hard_link(&target, dir.join(".WeixinChannels_demo.mogu.lock")).unwrap();

    assert!(matches!(
        acquire_path_claim(dir.as_path(), Some("WeixinChannels_demo"), 0).await,
        Err(Error::Storage { .. })
    ));
    assert_eq!(std::fs::read(&target).unwrap(), b"unchanged");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn lock_file_identity_rejects_a_replaced_inode() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    let lock_path = dir.join(".WeixinChannels_demo.mogu.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    assert!(claim_file_is_current(&file, &lock_path));

    std::fs::remove_file(&lock_path).unwrap();
    std::fs::write(&lock_path, b"").unwrap();
    assert!(!claim_file_is_current(&file, &lock_path));

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn downloaded_media_holds_its_path_claim_until_keep() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("WeixinChannels_demo.mp4");
    std::fs::write(&path, b"data").unwrap();
    let claim = acquire_path_claim(dir.as_path(), Some("WeixinChannels_demo"), 0)
        .await
        .unwrap()
        .expect("deterministic paths must acquire a claim");
    let media = DownloadedMedia::new(path.clone(), 4).with_path_claim(Some(Arc::new(claim)));

    assert!(
        tokio::time::timeout(
            Duration::from_millis(30),
            acquire_path_claim(dir.as_path(), Some("WeixinChannels_demo"), 0),
        )
        .await
        .is_err()
    );
    assert_eq!(media.keep(), path);
    #[cfg(unix)]
    assert!(!dir.join(".WeixinChannels_demo.mogu.lock").exists());
    assert!(
        tokio::time::timeout(
            Duration::from_secs(1),
            acquire_path_claim(dir.as_path(), Some("WeixinChannels_demo"), 0),
        )
        .await
        .unwrap()
        .unwrap()
        .is_some()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn reused_download_keeps_competing_calls_serialized() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    let mut bytes = vec![
        0, 0, 0, 16, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0, 0, 0, 0,
    ];
    bytes.resize(2048, 0);
    let path = dir.join("WeixinChannels_demo.mp4");
    write_private(&path, bytes);
    let downloader = MediaDownloader::with_allowed_hosts(&dir, ["example.com"])
        .unwrap()
        .with_file_stem("WeixinChannels_demo");
    let source = MediaSource {
        url: Url::parse("https://example.com/video.mp4").unwrap(),
        codec: VideoCodec::H264,
        provenance: MediaSourceKind::Direct,
        width: None,
        height: None,
        size_hint: Some(2048),
        decode_key: None,
        label: None,
        bitrate_bps: None,
        duration_secs: None,
        thumb_url: None,
    };

    let first = downloader.download(&source).await.unwrap();
    assert!(first.skipped);
    let contender = downloader.clone();
    let contender_source = source.clone();
    let mut second = tokio::spawn(async move { contender.download(&contender_source).await });
    assert!(
        tokio::time::timeout(Duration::from_millis(30), &mut second)
            .await
            .is_err()
    );

    assert_eq!(first.keep(), path);
    let second = tokio::time::timeout(Duration::from_secs(1), second)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(second.skipped);
    assert_eq!(second.keep(), path);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn media_task_path_confines_untrusted_stems_to_the_workspace() {
    let dir = test_workspace();
    let url = Url::parse("https://cdn.example/v.mp4").unwrap();
    let path = media_task_path(dir.as_path(), &url, Some("../../outside/video"), 0);

    assert_eq!(path.parent(), Some(dir.as_path()));
    assert_eq!(path.file_name().unwrap(), "outside_video.mp4");
    assert_eq!(safe_file_stem("___"), None);
}

#[test]
fn with_file_stem_is_exposed_on_downloader() {
    let downloader = MediaDownloader::with_allowed_hosts(test_workspace(), ["finder.video.qq.com"])
        .unwrap()
        .with_file_stem("WeixinChannels_AzJ7CGPYWD");
    assert_eq!(downloader.file_stem(), Some("WeixinChannels_AzJ7CGPYWD"));
}

#[test]
fn with_file_stem_sanitizes_path_components() {
    let downloader = MediaDownloader::with_allowed_hosts(test_workspace(), ["finder.video.qq.com"])
        .unwrap()
        .with_file_stem("../Weixin Channels/clip");
    assert_eq!(downloader.file_stem(), Some("Weixin_Channels_clip"));
}

#[test]
fn accepts_only_reviewed_https_media_urls() {
    let allowed = allowed_hosts();
    let valid = Url::parse("https://finder.video.qq.com/path?token=secret").unwrap();
    assert_eq!(
        validate_media_url(&valid, &allowed).unwrap(),
        "finder.video.qq.com"
    );

    for raw in [
        "http://finder.video.qq.com/path",
        "https://user:pass@finder.video.qq.com/path",
        "https://finder.video.qq.com/path#fragment",
        "https://finder.video.qq.com.evil.test/path",
        "https://finder.video.qq.com./path",
        "https://qq.com/path",
        "https://127.0.0.1/path",
        "https://finder.video.qq.com:0/path",
    ] {
        let url = Url::parse(raw).unwrap();
        assert!(validate_media_url(&url, &allowed).is_err(), "{raw}");
    }

    let non_default_port =
        Url::parse("https://finder.video.qq.com:20443/path?token=secret").unwrap();
    assert_eq!(
        validate_media_url(&non_default_port, &allowed).unwrap(),
        "finder.video.qq.com"
    );
}

#[tokio::test]
async fn direct_url_download_still_rejects_disallowed_hosts_before_network_io() {
    let downloader = MediaDownloader::with_options(
        test_workspace(),
        HashSet::from(["allowed.example".to_owned()]),
        Duration::from_secs(17),
        DownloadRequestIdentity::default(),
    )
    .unwrap();
    let disallowed = Url::parse("https://127.0.0.1/cover.jpg").unwrap();

    let error = downloader.download_url(&disallowed).await.unwrap_err();
    assert!(matches!(error, Error::Download(_)));
}

#[test]
fn classifies_non_public_ipv4_addresses() {
    for raw in [
        "0.0.0.0",
        "10.1.2.3",
        "100.64.0.1",
        "127.0.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "192.168.1.1",
        "198.18.0.1",
        "224.0.0.1",
    ] {
        assert!(is_forbidden_ip(raw.parse().unwrap()), "{raw}");
    }
    assert!(!is_forbidden_ip("1.1.1.1".parse().unwrap()));
}

#[test]
fn classifies_non_public_ipv6_addresses() {
    for raw in [
        "::",
        "::1",
        "::127.0.0.1",
        "64:ff9b:1::1",
        "100::1",
        "2001:2::1",
        "2001:20::1",
        "3fff::1",
        "5f00::1",
        "fc00::1",
        "fe80::1",
        "ff02::1",
        "2001:db8::1",
    ] {
        assert!(is_forbidden_ip(raw.parse().unwrap()), "{raw}");
    }
    assert!(!is_forbidden_ip("2606:4700:4700::1111".parse().unwrap()));
    assert!(is_forbidden_ip("::ffff:127.0.0.1".parse().unwrap()));
}

#[cfg(unix)]
#[test]
fn preserves_disk_headroom_before_accepting_a_write() {
    let reserve = u128::from(MIN_FREE_DISK_BYTES);

    assert!(!disk_space_is_sufficient(reserve - 1, 0));
    assert!(disk_space_is_sufficient(reserve, 0));
    assert!(!disk_space_is_sufficient(reserve + 9, 10));
    assert!(disk_space_is_sufficient(reserve + 10, 10));
}

#[tokio::test]
async fn cleanup_is_idempotent() {
    let directory =
        std::env::temp_dir().join(format!("mogu-downloader-test-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("media");
    std::fs::write(&path, b"test").unwrap();
    let media = DownloadedMedia::new(path.clone(), 4);

    media.cleanup().await.unwrap();
    media.cleanup().await.unwrap();
    assert!(!path.exists());
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn reports_each_crossed_threshold_once_after_writes() {
    let directory =
        std::env::temp_dir().join(format!("mogu-progress-test-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("media");
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    let pending_file = PendingFile::new(path.clone(), file);

    let events = Arc::new(Mutex::new(Vec::new()));
    let callback_events = Arc::clone(&events);
    let callback: ProgressCallback = Arc::new(move |progress| {
        callback_events.lock().unwrap().push(progress);
    });
    let (reporter, guard) = ProgressReporter::new(Some(8), Some(callback), 0);
    let guard = guard.unwrap();

    let (sender, mut receiver) = mpsc::channel(4);
    sender.try_send(vec![1, 2]).unwrap();
    sender.try_send(vec![3, 4, 5, 6]).unwrap();
    sender.try_send(vec![7, 8]).unwrap();
    drop(sender);

    let disk_write_budget = Arc::new(StdMutex::new(DiskWriteBudget::default()));
    let mut outcome =
        write_chunks(pending_file, &mut receiver, reporter, disk_write_budget, 0).unwrap();
    assert_eq!(
        std::fs::read(&outcome.media.path).unwrap(),
        (1_u8..=8).collect::<Vec<_>>()
    );
    let percents: Vec<u8> = events.lock().unwrap().iter().map(|e| e.percent).collect();
    assert!(percents.contains(&20));
    assert!(percents.contains(&25));
    assert!(percents.contains(&75));
    assert_eq!(*percents.last().unwrap(), 99);
    assert!(!percents.contains(&100));

    outcome
        .progress_reporter
        .as_mut()
        .unwrap()
        .report_complete(outcome.media.bytes);
    let percents: Vec<u8> = events.lock().unwrap().iter().map(|e| e.percent).collect();
    assert_eq!(*percents.last().unwrap(), 100);
    assert!(percents.contains(&100));
    let event_count = percents.len();
    outcome
        .progress_reporter
        .as_mut()
        .unwrap()
        .report_complete(outcome.media.bytes);
    assert_eq!(events.lock().unwrap().len(), event_count);

    drop(guard);
    drop(outcome);
    assert!(!path.exists());
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn does_not_report_percent_without_a_trusted_total() {
    let callback: ProgressCallback = Arc::new(|_| panic!("unexpected progress event"));
    let (reporter, guard) = ProgressReporter::new(None, Some(callback), 0);
    assert!(reporter.is_none());
    assert!(guard.is_none());
}

#[test]
fn progress_guard_suppresses_events_after_cancellation() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let callback_events = Arc::clone(&events);
    let callback: ProgressCallback = Arc::new(move |progress| {
        callback_events.lock().unwrap().push(progress);
    });
    let (mut reporter, guard) = ProgressReporter::new(Some(100), Some(callback), 0);
    drop(guard);

    reporter.as_mut().unwrap().report_intermediate(75);
    reporter.as_mut().unwrap().report_complete(100);

    assert!(events.lock().unwrap().is_empty());
}

#[test]
fn resumed_progress_does_not_replay_completed_thresholds() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let callback_events = Arc::clone(&events);
    let callback: ProgressCallback = Arc::new(move |progress| {
        callback_events.lock().unwrap().push(progress.percent);
    });
    let (mut reporter, _guard) = ProgressReporter::new(Some(100), Some(callback), 60);

    reporter.as_mut().unwrap().report_intermediate(65);

    assert_eq!(events.lock().unwrap().as_slice(), &[61, 62, 63, 64, 65]);
}

#[test]
fn effective_resume_offset_handles_partial_and_full_ok() {
    use reqwest::StatusCode;
    assert_eq!(effective_resume_offset(0, StatusCode::OK), Some(0));
    assert_eq!(
        effective_resume_offset(100, StatusCode::PARTIAL_CONTENT),
        Some(100)
    );
    assert_eq!(effective_resume_offset(100, StatusCode::OK), Some(0));
    assert_eq!(effective_resume_offset(100, StatusCode::NOT_FOUND), None);
}

#[test]
fn parses_and_validates_content_ranges() {
    use reqwest::header::{CONTENT_RANGE, HeaderMap, HeaderValue};

    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_RANGE,
        HeaderValue::from_static("bytes 100-199/1000"),
    );
    let range = parse_content_range(&headers).unwrap();
    assert_eq!(range.start, Some(100));
    assert_eq!(range.end, Some(199));
    assert_eq!(range.total, Some(1000));
    assert_eq!(range.response_length(), Some(100));

    headers.insert(CONTENT_RANGE, HeaderValue::from_static("bytes */1000"));
    let range = parse_content_range(&headers).unwrap();
    assert_eq!(
        (range.start, range.end, range.total),
        (None, None, Some(1000))
    );

    for invalid in ["items 0-1/2", "bytes 2-1/3", "bytes 0-3/3"] {
        headers.insert(
            CONTENT_RANGE,
            HeaderValue::from_bytes(invalid.as_bytes()).unwrap(),
        );
        assert!(parse_content_range(&headers).is_none(), "{invalid}");
    }
}

#[test]
fn extension_from_url_guesses_common_types() {
    assert_eq!(
        extension_from_url(&Url::parse("https://x/a/b.mp4?x=1").unwrap()),
        "mp4"
    );
    assert_eq!(
        extension_from_url(&Url::parse("https://p3.douyinpic.com/img.jpeg").unwrap()),
        "jpg"
    );
    assert_eq!(
        extension_from_url(&Url::parse("https://x/play/?video_id=1").unwrap()),
        "mp4"
    );
    assert_eq!(
        extension_from_url(
            &Url::parse("https://finder.video.qq.com/251/20302/stodownload?encfilekey=k&token=t")
                .unwrap()
        ),
        "mp4"
    );
    assert_eq!(
        extension_from_url(
            &Url::parse(
                "https://finder.video.qq.com/251/20304/stodownload?encfilekey=k&token=t&picformat=200&wxampicformat=503"
            )
            .unwrap()
        ),
        "jpg"
    );
}

#[test]
fn extension_from_content_type_maps_common_mimes() {
    assert_eq!(extension_from_content_type("video/mp4"), Some("mp4"));
    assert_eq!(
        extension_from_content_type("video/mp4; charset=binary"),
        Some("mp4")
    );
    assert_eq!(extension_from_content_type("image/jpeg"), Some("jpg"));
    assert_eq!(extension_from_content_type("video/mpeg"), Some("mpg"));
    assert_eq!(extension_from_content_type("video/mp2t"), Some("ts"));
    assert_eq!(extension_from_content_type("audio/aac"), Some("aac"));
    assert_eq!(extension_from_content_type("image/avif"), Some("avif"));
    assert_eq!(
        extension_from_content_type("application/octet-stream"),
        None
    );
    assert_eq!(extension_from_content_type("image/svg+xml"), None);
}

#[test]
fn transport_stream_signature_requires_multiple_packets() {
    let mut transport_stream = vec![0_u8; 377];
    transport_stream[0] = 0x47;
    transport_stream[188] = 0x47;
    transport_stream[376] = 0x47;

    assert!(looks_like_media_header(&transport_stream));
    assert!(!looks_like_media_header(&[0x47; 16]));
}

#[test]
fn mpeg_audio_signature_rejects_reserved_header_fields() {
    assert!(looks_like_media_header(&[0xff, 0xfb, 0x90, 0x64]));
    assert!(!looks_like_media_header(&[0xff, 0xe8, 0x90, 0x64]));
    assert!(!looks_like_media_header(&[0xff, 0xfb, 0xf0, 0x64]));
}

#[test]
fn recognizes_common_stream_container_signatures() {
    assert!(looks_like_media_header(b"OggS\0\x02payload"));
    assert!(looks_like_media_header(&[0, 0, 1, 0xba, 0, 0, 0, 0]));
    assert!(looks_like_media_header(&[
        0xff, 0xf1, 0x50, 0x80, 0, 0x1f, 0xfc,
    ]));
}

#[test]
fn path_with_better_extension_only_upgrades_bin() {
    let dir = test_workspace();
    let bin = dir.join("clip.bin");
    let mp4 = dir.join("clip.mp4");
    assert_eq!(
        path_with_better_extension(bin.clone(), "mp4"),
        dir.join("clip.mp4")
    );
    assert_eq!(path_with_better_extension(mp4.clone(), "jpg"), mp4);
    assert_eq!(path_with_better_extension(bin, "bin"), dir.join("clip.bin"));
}

#[tokio::test]
async fn existing_media_file_reports_only_regular_files_with_a_media_header() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("weixin_channels_demo.mp4");
    write_private(&path, jpeg(2048));

    // The length is reported as-is: the caller confirms it before reuse.
    let found = existing_media_file(dir.as_path(), Some("weixin_channels_demo"), 0, "mp4")
        .await
        .expect("should find a local media file");
    assert_eq!(found, (path, 2048));
    assert!(
        existing_media_file(dir.as_path(), None, 0, "mp4")
            .await
            .is_none()
    );

    // The preferred extension is tried first, then every known extension.
    write_private(dir.join("weixin_channels_demo_2.jpg"), jpeg(64));
    let found = existing_media_file(dir.as_path(), Some("weixin_channels_demo"), 2, "bin")
        .await
        .unwrap();
    assert_eq!(found, (dir.join("weixin_channels_demo_2.jpg"), 64));

    let invalid = dir.join("invalid.mp4");
    std::fs::write(&invalid, vec![b'x'; 2048]).unwrap();
    assert!(
        existing_media_file(dir.as_path(), Some("invalid"), 0, "mp4")
            .await
            .is_none()
    );
    std::fs::write(dir.join("empty.mp4"), []).unwrap();
    assert!(
        existing_media_file(dir.as_path(), Some("empty"), 0, "mp4")
            .await
            .is_none()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn existing_media_file_never_reuses_a_symlink() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("outside.mp4");
    std::fs::write(&target, jpeg(2048)).unwrap();
    std::os::unix::fs::symlink(&target, dir.join("weixin_channels_demo.mp4")).unwrap();

    assert!(
        existing_media_file(dir.as_path(), Some("weixin_channels_demo"), 0, "mp4",)
            .await
            .is_none()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Writes a file the way the downloader leaves it: owned by this user and
/// readable by nobody else.
fn write_private(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) {
    std::fs::write(&path, bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn files_other_users_could_have_written_are_never_reused_or_resumed() {
    use std::os::unix::fs::PermissionsExt;

    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    let url = slot_url(SLOT_URL);
    // A file anyone could have written, sitting under the slot's final name...
    std::fs::write(dir.join("slot.mp4"), jpeg(2048)).unwrap();
    std::fs::set_permissions(dir.join("slot.mp4"), std::fs::Permissions::from_mode(0o666)).unwrap();
    // ...and one sitting on the resume path of this exact URL.
    let partial = partial_task_path(&media_task_path(&dir, &url, Some("slot"), 0), &url);
    std::fs::write(&partial, b"AAAA").unwrap();
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o666)).unwrap();
    let origin = ScriptedOrigin::new([Step::Body(
        StatusCode::OK,
        &[("content-length", "6")],
        b"BBCCDE",
    )]);

    let media = transfer(&slot_downloader(&dir), &url, None, None, &origin)
        .await
        .unwrap();

    // Neither plant was trusted: the transfer started from zero and replaced
    // the planted file instead of reusing or appending to it.
    assert!(!media.skipped);
    assert_eq!(origin.requested(), [0]);
    assert_eq!(std::fs::read(dir.join("slot.mp4")).unwrap(), b"BBCCDE");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn trusted_own_files_may_be_readable_but_never_writable_by_others() {
    use std::os::unix::fs::PermissionsExt;

    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("probe");
    std::fs::write(&path, b"x").unwrap();
    for mode in [0o600, 0o640, 0o644, 0o755] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(
            is_trusted_own_file(&std::fs::symlink_metadata(&path).unwrap()),
            "mode {mode:o} belongs to this user alone"
        );
    }
    for mode in [0o620, 0o660, 0o666, 0o775, 0o777] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(
            !is_trusted_own_file(&std::fs::symlink_metadata(&path).unwrap()),
            "mode {mode:o} lets another user write the file"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn a_download_made_readable_for_others_is_still_reused() {
    use std::os::unix::fs::PermissionsExt;

    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    write_private(dir.join("slot.mp4"), jpeg(2048));
    // Sharing a download does not make it somebody else's file.
    std::fs::set_permissions(dir.join("slot.mp4"), std::fs::Permissions::from_mode(0o644)).unwrap();
    let origin = ScriptedOrigin::new([]);

    let media = transfer(
        &slot_downloader(&dir),
        &slot_url(SLOT_URL),
        Some(2048),
        None,
        &origin,
    )
    .await
    .unwrap();

    assert!(media.skipped);
    assert!(origin.requested().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A minimal JPEG: enough for the local-file reuse check.
fn jpeg(len: usize) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0];
    bytes.resize(len, 0x5a);
    bytes
}

/// Names of the in-progress files left in `dir`.
fn partial_files(dir: &Path) -> Vec<String> {
    let mut names = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".part"))
        .collect::<Vec<_>>();
    names.sort();
    names
}

enum Step {
    /// A response carrying only a status.
    Status(StatusCode),
    /// A response with headers and an in-memory body.
    Body(
        StatusCode,
        &'static [(&'static str, &'static str)],
        &'static [u8],
    ),
}

/// Offline stand-in for `follow_redirects` that records every resume offset.
struct ScriptedOrigin {
    steps: Mutex<std::collections::VecDeque<Step>>,
    requested: Mutex<Vec<u64>>,
}

impl ScriptedOrigin {
    fn new(steps: impl IntoIterator<Item = Step>) -> Arc<Self> {
        Arc::new(Self {
            steps: Mutex::new(steps.into_iter().collect()),
            requested: Mutex::new(Vec::new()),
        })
    }

    fn fetch(self: &Arc<Self>) -> Fetch<'static> {
        let origin = Arc::clone(self);
        Arc::new(move |resume_from: u64| {
            let origin = Arc::clone(&origin);
            Box::pin(async move { origin.respond(resume_from) })
                as BoxFuture<'static, Result<Response>>
        })
    }

    fn respond(&self, resume_from: u64) -> Result<Response> {
        self.requested.lock().unwrap().push(resume_from);
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Step::Status(StatusCode::INTERNAL_SERVER_ERROR));
        let (status, headers, body): (StatusCode, &[(&str, &str)], &[u8]) = match step {
            Step::Status(status) => (status, &[], &[]),
            Step::Body(status, headers, body) => (status, headers, body),
        };
        let mut builder = ::http::Response::builder().status(status);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        Ok(Response::from(
            builder
                .body(Vec::from(body))
                .expect("synthetic response headers are valid"),
        ))
    }

    fn requested(&self) -> Vec<u64> {
        self.requested.lock().unwrap().clone()
    }
}

const SLOT_URL: &str = "https://example.com/clip.mp4";

fn slot_url(raw: &str) -> Url {
    Url::parse(raw).unwrap()
}

fn slot_downloader(dir: &Path) -> MediaDownloader {
    MediaDownloader::with_allowed_hosts(dir, ["example.com"])
        .unwrap()
        .with_file_stem("slot")
}

async fn transfer(
    downloader: &MediaDownloader,
    url: &Url,
    size_hint: Option<u64>,
    decode_key: Option<u64>,
    origin: &Arc<ScriptedOrigin>,
) -> Result<DownloadedMedia> {
    downloader
        .download_slot(url, size_hint, None, decode_key, 0, origin.fetch())
        .await
}

/// Writes the in-progress file an interrupted transfer of `url` would leave.
fn write_interrupted_partial(dir: &Path, url: &Url, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let final_path = media_task_path(dir, url, Some("slot"), 0);
    let partial = partial_task_path(&final_path, url);
    write_private(&partial, bytes);
    partial
}

#[tokio::test]
async fn publishes_only_complete_transfers_under_the_final_name() {
    let dir = test_workspace();
    let origin = ScriptedOrigin::new([Step::Body(
        StatusCode::OK,
        &[("content-length", "6")],
        b"abcdef",
    )]);

    let media = transfer(
        &slot_downloader(&dir),
        &slot_url(SLOT_URL),
        Some(6),
        None,
        &origin,
    )
    .await
    .unwrap();

    assert!(!media.skipped);
    assert_eq!(media.bytes, 6);
    assert_eq!(media.keep(), dir.join("slot.mp4"));
    assert_eq!(std::fs::read(dir.join("slot.mp4")).unwrap(), b"abcdef");
    assert!(partial_files(&dir).is_empty());
    assert_eq!(origin.requested(), [0]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn reuses_a_file_confirmed_by_a_trusted_size_without_a_request() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    write_private(dir.join("slot.mp4"), jpeg(2048));
    // A stale partial from an interrupted forced re-download is cleaned up too.
    std::fs::write(dir.join("slot.mp4.0000000000000001.part"), b"stale").unwrap();
    let origin = ScriptedOrigin::new([]);

    let media = transfer(
        &slot_downloader(&dir),
        &slot_url(SLOT_URL),
        Some(2048),
        None,
        &origin,
    )
    .await
    .unwrap();

    assert!(media.skipped);
    assert_eq!(media.keep(), dir.join("slot.mp4"));
    assert!(origin.requested().is_empty());
    assert!(partial_files(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn asks_the_origin_before_reusing_an_unconfirmed_local_file() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    write_private(dir.join("slot.mp4"), jpeg(2048));
    // No size hint is available; the origin confirms the local length.
    let origin = ScriptedOrigin::new([Step::Body(
        StatusCode::RANGE_NOT_SATISFIABLE,
        &[("content-range", "bytes */2048")],
        b"",
    )]);

    let media = transfer(
        &slot_downloader(&dir),
        &slot_url(SLOT_URL),
        None,
        None,
        &origin,
    )
    .await
    .unwrap();

    assert!(media.skipped);
    assert_eq!(media.bytes, 2048);
    assert_eq!(origin.requested(), [2048]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn replaces_an_unconfirmed_local_file_only_after_a_complete_transfer() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    write_private(dir.join("slot.mp4"), jpeg(2048));
    // The hint disagrees with the local file, so the origin decides: the local
    // copy is a prefix of a different rendition and must be replaced.
    let origin = ScriptedOrigin::new([
        Step::Body(
            StatusCode::PARTIAL_CONTENT,
            &[("content-range", "bytes 2048-4095/4096")],
            b"",
        ),
        Step::Body(StatusCode::OK, &[("content-length", "8")], b"newdata!"),
    ]);

    let media = transfer(
        &slot_downloader(&dir),
        &slot_url(SLOT_URL),
        Some(1024),
        None,
        &origin,
    )
    .await
    .unwrap();

    assert!(!media.skipped);
    assert_eq!(origin.requested(), [2048, 0]);
    assert_eq!(std::fs::read(dir.join("slot.mp4")).unwrap(), b"newdata!");
    assert!(partial_files(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn falls_back_to_full_fetch_when_existing_file_probe_returns_unmatched_416() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    write_private(dir.join("slot.mp4"), jpeg(2048));
    // The remote asset is smaller than the existing file, so the probe gets a
    // 416 whose total does not match; the downloader must still fetch from 0.
    let origin = ScriptedOrigin::new([
        Step::Body(
            StatusCode::RANGE_NOT_SATISFIABLE,
            &[("content-range", "bytes */8")],
            b"",
        ),
        Step::Body(StatusCode::OK, &[("content-length", "8")], b"smaller!"),
    ]);

    let media = transfer(
        &slot_downloader(&dir),
        &slot_url(SLOT_URL),
        None,
        None,
        &origin,
    )
    .await
    .unwrap();

    assert!(!media.skipped);
    assert_eq!(origin.requested(), [2048, 0]);
    assert_eq!(std::fs::read(dir.join("slot.mp4")).unwrap(), b"smaller!");
    assert!(partial_files(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn never_removes_the_existing_file_when_the_replacement_fails() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    write_private(dir.join("slot.mp4"), jpeg(2048));
    let origin = ScriptedOrigin::new([Step::Status(StatusCode::NOT_FOUND)]);

    let error = transfer(
        &slot_downloader(&dir),
        &slot_url(SLOT_URL),
        None,
        None,
        &origin,
    )
    .await
    .unwrap_err();

    assert!(matches!(error, Error::NotFound));
    assert_eq!(std::fs::read(dir.join("slot.mp4")).unwrap(), jpeg(2048));
    assert!(partial_files(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_different_source_never_appends_to_an_interrupted_partial() {
    let dir = test_workspace();
    let first = slot_url("https://example.com/clip.mp4?variant=first");
    let second = slot_url("https://example.com/clip.mp4?variant=second");
    write_interrupted_partial(&dir, &first, b"AAAA");
    let origin = ScriptedOrigin::new([Step::Body(
        StatusCode::OK,
        &[("content-length", "6")],
        b"BBCCDE",
    )]);
    let downloader = slot_downloader(&dir).with_skip_existing(false);

    let media = transfer(&downloader, &second, None, None, &origin)
        .await
        .unwrap();

    // The second variant starts from zero; none of the first variant's bytes
    // survive, and its stale partial is discarded.
    assert_eq!(origin.requested(), [0]);
    assert_eq!(std::fs::read(dir.join("slot.mp4")).unwrap(), b"BBCCDE");
    assert!(partial_files(&dir).is_empty());
    drop(media);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn resumes_only_a_partial_written_for_the_same_url() {
    let dir = test_workspace();
    let url = slot_url(SLOT_URL);
    write_interrupted_partial(&dir, &url, b"ABCD");
    let origin = ScriptedOrigin::new([Step::Body(
        StatusCode::PARTIAL_CONTENT,
        &[("content-range", "bytes 4-7/8"), ("content-length", "4")],
        b"EFGH",
    )]);

    let media = transfer(&slot_downloader(&dir), &url, None, None, &origin)
        .await
        .unwrap();

    assert_eq!(origin.requested(), [4]);
    assert_eq!(media.bytes, 8);
    assert_eq!(std::fs::read(dir.join("slot.mp4")).unwrap(), b"ABCDEFGH");
    assert!(partial_files(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn restarts_when_the_origin_rejects_the_partial() {
    let dir = test_workspace();
    let url = slot_url(SLOT_URL);
    write_interrupted_partial(&dir, &url, b"ABCD");
    let origin = ScriptedOrigin::new([
        Step::Status(StatusCode::RANGE_NOT_SATISFIABLE),
        Step::Body(StatusCode::OK, &[("content-length", "3")], b"XYZ"),
    ]);

    let media = transfer(&slot_downloader(&dir), &url, None, None, &origin)
        .await
        .unwrap();

    assert_eq!(origin.requested(), [4, 0]);
    assert_eq!(std::fs::read(dir.join("slot.mp4")).unwrap(), b"XYZ");
    drop(media);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn keyed_media_is_validated_before_it_is_published() {
    let dir = test_workspace();
    let url = slot_url("https://example.com/stodownload?encfilekey=k");
    let origin = ScriptedOrigin::new([Step::Body(
        StatusCode::OK,
        &[("content-length", "9")],
        b"encrypted",
    )]);

    let error = transfer(
        &slot_downloader(&dir).with_decryptor(Some(reject_decrypt)),
        &url,
        None,
        Some(1),
        &origin,
    )
    .await
    .unwrap_err();

    assert!(matches!(error, Error::InvalidMedia(_)));
    // An undecryptable transfer never reaches the final name.
    assert!(!dir.join("slot.mp4").exists());
    assert!(partial_files(&dir).is_empty());

    let origin = ScriptedOrigin::new([Step::Body(
        StatusCode::OK,
        &[("content-length", "9")],
        b"encrypted",
    )]);
    let media = transfer(
        &slot_downloader(&dir).with_decryptor(Some(write_valid_bmff)),
        &url,
        None,
        Some(1),
        &origin,
    )
    .await
    .unwrap();
    let path = media.keep();
    assert_eq!(path, dir.join("slot.mp4"));
    assert_eq!(&std::fs::read(&path).unwrap()[4..8], b"ftyp");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn partial_paths_bind_the_slot_to_one_source_url() {
    let dir = test_workspace();
    let first = slot_url("https://example.com/clip.mp4?variant=first");
    let second = slot_url("https://example.com/clip.mp4?variant=second");
    let final_path = media_task_path(&dir, &first, Some("slot"), 0);
    let partial = partial_task_path(&final_path, &first);

    assert_eq!(final_path, dir.join("slot.mp4"));
    assert_eq!(partial, partial_task_path(&final_path, &first));
    assert_ne!(partial, partial_task_path(&final_path, &second));
    assert_eq!(partial.parent(), Some(dir.as_path()));
    let name = partial.file_name().unwrap().to_str().unwrap();
    assert!(
        name.starts_with("slot.mp4.") && name.ends_with(".part"),
        "{name}"
    );
    // The final name never carries the partial suffix.
    assert!(!final_path.to_string_lossy().ends_with(".part"));
}

#[tokio::test]
async fn stale_partials_of_other_urls_are_discarded() {
    let dir = test_workspace();
    std::fs::create_dir_all(&dir).unwrap();
    for name in [
        "slot.mp4.0000000000000001.part",
        "slot.mp4.0000000000000002.part",
        "slot_1.mp4.0000000000000001.part",
        "slot.mp4",
    ] {
        std::fs::write(dir.join(name), b"x").unwrap();
    }
    let keep = dir.join("slot.mp4.0000000000000002.part");

    discard_stale_partials(&dir.join("slot.mp4"), Some(&keep)).await;

    assert!(!dir.join("slot.mp4.0000000000000001.part").exists());
    assert!(keep.is_file());
    // Other sequences and the finished file are untouched.
    assert!(dir.join("slot_1.mp4.0000000000000001.part").is_file());
    assert!(dir.join("slot.mp4").is_file());

    discard_stale_partials(&dir.join("slot.mp4"), None).await;
    assert!(!keep.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn rejects_a_transfer_that_cannot_fit_before_writing() {
    let dir = test_workspace();
    let origin = ScriptedOrigin::new([Step::Body(
        StatusCode::OK,
        &[("content-length", "18446744073709551615")],
        b"",
    )]);

    let error = transfer(
        &slot_downloader(&dir),
        &slot_url(SLOT_URL),
        None,
        None,
        &origin,
    )
    .await
    .unwrap_err();

    assert!(
        matches!(&error, Error::Storage { source, .. } if source.to_string().contains("Insufficient disk space")),
        "{error:?}"
    );
    assert!(partial_files(&dir).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn public_download_futures_stay_send() {
    fn assert_send<T: Send>(_: impl FnOnce() -> T) {}

    let downloader = slot_downloader(&test_workspace());
    let source = MediaSource {
        url: slot_url(SLOT_URL),
        codec: VideoCodec::H264,
        provenance: MediaSourceKind::Direct,
        width: None,
        height: None,
        size_hint: None,
        decode_key: None,
        label: None,
        bitrate_bps: None,
        duration_secs: None,
        thumb_url: None,
    };
    assert_send(|| downloader.download(&source));
    assert_send(|| downloader.download_indexed(&source, 1));
    assert_send(|| downloader.download_all([&source]));
    assert_send(|| downloader.download_playable([&source]));
    assert_send(|| downloader.download_url(&source.url));
    let callback = |_: DownloadProgress| {};
    assert_send(|| downloader.download_with_progress(&source, callback));
    assert_send(|| downloader.download_playable_with_progress([&source], |_| {}));
}

#[test]
fn into_path_disarms_drop_cleanup() {
    let dir = std::env::temp_dir().join(format!("mogu-keep-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("keep.bin");
    std::fs::write(&path, b"hi").unwrap();
    let media = DownloadedMedia::new(path.clone(), 2);
    let kept = media.into_path();
    assert_eq!(kept, path);
    assert!(path.exists());
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&dir).unwrap();
}

#[test]
fn with_timeout_tightens_request_timeout() {
    let downloader = MediaDownloader::with_options(
        test_workspace(),
        HashSet::from(["example.com".to_owned()]),
        Duration::from_secs(120),
        DownloadRequestIdentity::default(),
    )
    .unwrap();
    let tighter = downloader.with_timeout(Duration::from_secs(30)).unwrap();
    assert_eq!(tighter.request_timeout, Duration::from_secs(30));
    assert!(downloader.with_timeout(Duration::ZERO).is_err());
}

fn write_valid_bmff<'a>(
    path: &'a Path,
    _key: u64,
) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
    Box::pin(async move {
        let mut bytes = vec![0_u8; 24];
        bytes[0..4].copy_from_slice(&24_u32.to_be_bytes());
        bytes[4..8].copy_from_slice(b"ftyp");
        bytes[8..12].copy_from_slice(b"isom");
        tokio::fs::write(path, bytes).await?;
        Ok(true)
    })
}

fn reject_decrypt<'a>(
    _path: &'a Path,
    _key: u64,
) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
    Box::pin(async { Err(Error::InvalidMedia("wrong key".to_owned())) })
}

fn temp_media_file(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("mogu-decrypt-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, b"encrypted").unwrap();
    (dir, path)
}

#[tokio::test]
async fn decrypt_hook_accepts_valid_bmff_and_keeps_the_file() {
    let (dir, path) = temp_media_file("video.mp4");
    let media = DownloadedMedia::new(path.clone(), 9);

    let media = decrypt_downloaded_media(media, Some(7), Some(write_valid_bmff))
        .await
        .unwrap();
    let kept = media.into_path();
    let bytes = std::fs::read(&kept).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn failed_decryption_removes_the_partial_file() {
    let (dir, path) = temp_media_file("video.mp4");
    let media = DownloadedMedia::new(path.clone(), 9);

    let error = decrypt_downloaded_media(media, Some(1), Some(reject_decrypt))
        .await
        .unwrap_err();
    assert!(matches!(error, Error::InvalidMedia(_)));
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn keyed_media_without_a_decryptor_is_rejected() {
    let (dir, path) = temp_media_file("video.mp4");
    let media = DownloadedMedia::new(path.clone(), 9);

    let error = decrypt_downloaded_media(media, Some(1), None)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)));
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plain_media_passes_through_without_a_decryptor() {
    let (dir, path) = temp_media_file("image.jpg");
    let media = DownloadedMedia::new(path.clone(), 9);

    let media = decrypt_downloaded_media(media, None, None).await.unwrap();
    let kept = media.into_path();
    assert!(kept.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn if_range_validator_prefers_strong_etag_and_skips_weak_etag() {
    use reqwest::header::{ETAG, HeaderMap, HeaderValue, LAST_MODIFIED};

    let mut headers = HeaderMap::new();
    headers.insert(ETAG, HeaderValue::from_static("\"abc123\""));
    headers.insert(
        LAST_MODIFIED,
        HeaderValue::from_static("Wed, 21 Oct 2015 07:28:00 GMT"),
    );
    assert_eq!(
        extract_if_range_validator(&headers).as_deref(),
        Some("\"abc123\"")
    );

    headers.insert(ETAG, HeaderValue::from_static("W/\"weak\""));
    assert_eq!(strong_etag(&headers), None);
    assert_eq!(
        extract_if_range_validator(&headers).as_deref(),
        Some("Wed, 21 Oct 2015 07:28:00 GMT")
    );
}
