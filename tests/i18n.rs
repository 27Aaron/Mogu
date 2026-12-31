//! Integration tests for runtime locale switching across library and CLI.
//!
//! Kept in its own integration test binary so process-global locale changes
//! never race with parallel unit tests that assert the default `en` output.

use std::path::PathBuf;

use mogu::{
    Error, Locale, PlatformId, current_locale, platform_auth_spec, platform_spec, set_locale,
};

#[test]
fn switching_locales_updates_errors_platforms_and_guides() {
    assert_eq!(current_locale(), Locale::En);
    assert_eq!(
        Error::NotFound.to_string(),
        "Content not found, deleted, or unavailable"
    );
    assert_eq!(
        Error::ExternalToolMissing { tool: "yt-dlp" }.to_string(),
        "External tool not found: yt-dlp"
    );
    assert!(
        Error::Storage {
            path: PathBuf::from("/tmp/x"),
            source: std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        }
        .to_string()
        .starts_with("Storage operation failed: /tmp/x")
    );
    assert_eq!(PlatformId::Bilibili.display_name(), "Bilibili");
    assert_eq!(PlatformId::Bilibili.default_title(), "Bilibili Video");
    assert!(
        platform_spec(PlatformId::Weibo)
            .capability_note()
            .contains("anonymous")
    );

    set_locale(Locale::ZhCn);
    assert_eq!(current_locale(), Locale::ZhCn);
    assert_eq!(Error::NotFound.to_string(), "内容不存在、已删除或不可见");
    assert_eq!(PlatformId::Bilibili.display_name(), "哔哩哔哩");
    assert_eq!(PlatformId::Bilibili.default_title(), "哔哩哔哩视频");
    assert!(
        platform_spec(PlatformId::Bilibili)
            .capability_note()
            .contains("扫码登录")
    );
    assert!(
        platform_auth_spec(PlatformId::Bilibili)
            .unwrap()
            .cookie_guide()
            .contains("登录")
    );

    // Restore default at the end.
    set_locale(Locale::En);
}
