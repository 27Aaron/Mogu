//! Integration tests for runtime locale switching.

use std::path::PathBuf;

use mogu::{Error, Locale, current_locale, set_locale};

#[test]
fn switching_locales_updates_errors() {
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

    set_locale(Locale::ZhCn);
    assert_eq!(current_locale(), Locale::ZhCn);
    assert_eq!(Error::NotFound.to_string(), "内容不存在、已删除或不可见");

    // Restore default at the end.
    set_locale(Locale::En);
}
