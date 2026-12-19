//! Validated cookie credentials, QR login types, and private file persistence.

mod qr;

pub use qr::{
    AuthRequirement, PLATFORM_AUTH_SPECS, PlatformAuthSpec, QrLoginMode, QrPayload, QrPollStatus,
    platform_auth_spec,
};

use std::{
    ffi::OsString,
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
    sync::Arc,
};

use crate::{Error, PlatformId, Result};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

/// Credential state inferred without network access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialStatus {
    /// No credential is configured.
    Absent,
    /// The value lacks required session markers.
    Incomplete,
    /// The value has the expected local shape.
    Present,
}

/// Validated Cookie header value with redacted [`Debug`](std::fmt::Debug).
#[derive(Clone)]
pub struct CookieCredential {
    raw: Arc<str>,
}

impl CookieCredential {
    /// Returns `None` for empty or invalid HTTP header values.
    pub fn new(cookie: impl Into<String>) -> Option<Self> {
        let cookie = cookie.into();
        let trimmed = cookie.trim();
        if trimmed.is_empty()
            || reqwest::header::HeaderValue::from_bytes(trimmed.as_bytes()).is_err()
        {
            return None;
        }
        Some(Self {
            raw: Arc::from(trimmed),
        })
    }

    /// Normalizes a Cookie header string, `Cookie:`-prefixed string, or JSON object.
    pub fn parse_flexible(raw: impl AsRef<str>) -> Result<Self> {
        let trimmed = raw.as_ref().trim();
        if trimmed.is_empty() {
            return Err(Error::Config(crate::i18n::t("auth.cookie.empty").into()));
        }

        if trimmed.starts_with('{') {
            let value: serde_json::Value = serde_json::from_str(trimmed)
                .map_err(|_| Error::Config(crate::i18n::t("auth.cookie.json_invalid").into()))?;
            let object = value.as_object().ok_or_else(|| {
                Error::Config(crate::i18n::t("auth.cookie.json_not_object").into())
            })?;
            let mut pairs = Vec::with_capacity(object.len());
            for (key, val) in object {
                let key = key.trim();
                if key.is_empty() {
                    continue;
                }
                let val_str = match val {
                    serde_json::Value::Null => String::new(),
                    serde_json::Value::String(s) => s.trim().to_owned(),
                    other => other.to_string(),
                };
                pairs.push(format!("{key}={val_str}"));
            }
            let joined = pairs.join("; ");
            return Self::new(joined)
                .ok_or_else(|| Error::Config(crate::i18n::t("auth.cookie.invalid").into()));
        }

        let stripped = if trimmed
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("cookie:"))
        {
            trimmed[7..].trim()
        } else {
            trimmed
        };

        let normalized = stripped
            .split(';')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("; ");

        Self::new(normalized)
            .ok_or_else(|| Error::Config(crate::i18n::t("auth.cookie.invalid").into()))
    }

    /// Returns the raw Cookie header value.
    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

/// Evaluates whether a cookie string satisfies the local marker shape for `platform`.
pub fn assess_cookie_for_platform(platform: PlatformId, cookie: Option<&str>) -> CredentialStatus {
    let Some(raw) = cookie.map(str::trim).filter(|value| !value.is_empty()) else {
        return CredentialStatus::Absent;
    };
    let Some(spec) = platform_auth_spec(platform) else {
        return CredentialStatus::Present;
    };
    let required_ok = spec
        .required_cookie_keys
        .iter()
        .all(|key| cookie_value(raw, key).is_some_and(|v| !v.is_empty()));
    let any_ok = spec.any_cookie_keys.is_empty()
        || spec
            .any_cookie_keys
            .iter()
            .any(|key| cookie_value(raw, key).is_some_and(|v| !v.is_empty()));
    if required_ok && any_ok {
        CredentialStatus::Present
    } else {
        CredentialStatus::Incomplete
    }
}

impl std::fmt::Debug for CookieCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CookieCredential")
            .field("raw", &"<redacted>")
            .finish()
    }
}

/// Returns one value from a Cookie header.
pub fn cookie_value(cookie: &str, name: &str) -> Option<String> {
    cookie.split(';').find_map(|part| {
        let (key, value) = part.trim().split_once('=')?;
        (key == name).then(|| value.to_owned())
    })
}

/// Converts URL query pairs to a Cookie header and escapes commas as `%2C`.
pub fn query_string_to_cookie_header(query: &str) -> String {
    let query = query.strip_prefix('?').unwrap_or(query);
    let mut header = String::with_capacity(query.len());
    for part in query.split('&').filter(|part| !part.is_empty()) {
        if !header.is_empty() {
            header.push_str("; ");
        }
        for character in part.chars() {
            if character == ',' {
                header.push_str("%2C");
            } else {
                header.push(character);
            }
        }
    }
    header
}

/// Replaces `path` atomically with a private file holding `contents`.
///
/// The contents are written to a new `0600` sibling and renamed over `path`,
/// so a crash, a full disk, or a killed process between two writes can never
/// leave a truncated file behind.
pub fn write_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::t("auth.file.not_file_path"),
        )
    })?;
    let mut temporary_name = OsString::from(".");
    temporary_name.push(file_name);
    temporary_name.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let temporary = path.with_file_name(temporary_name);

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);

    let mut file = options.open(&temporary)?;
    let written = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn cookie_value_reads_markers() {
        let cookie = "a=1; SESSDATA=abc%2Cdef; bili_jct=xyz";
        assert_eq!(
            cookie_value(cookie, "SESSDATA").as_deref(),
            Some("abc%2Cdef")
        );
        assert_eq!(cookie_value(cookie, "bili_jct").as_deref(), Some("xyz"));
        assert!(cookie_value(cookie, "missing").is_none());
        assert_eq!(
            cookie_value("token=a=b=c", "token").as_deref(),
            Some("a=b=c")
        );
        assert!(cookie_value("not_token=x", "token").is_none());
    }

    #[test]
    fn query_string_to_cookie_header_matches_bbdown_shape() {
        let query = "DedeUserID=1&SESSDATA=a,b&bili_jct=tok";
        assert_eq!(
            query_string_to_cookie_header(query),
            "DedeUserID=1; SESSDATA=a%2Cb; bili_jct=tok"
        );
    }

    #[test]
    fn write_private_file_replaces_atomically_with_private_permissions() {
        let dir = std::env::temp_dir().join(format!("mogu-auth-write-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secret.txt");

        write_private_file(&path, b"first").unwrap();
        write_private_file(&path, b"second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");

        #[cfg(unix)]
        {
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, [OsString::from("secret.txt")]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cookie_credential_redacts_debug() {
        let cred = CookieCredential::new("SESSDATA=secret").unwrap();
        let debug = format!("{cred:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("secret"));
    }

    #[test]
    fn cookie_credential_rejects_header_injection() {
        assert!(CookieCredential::new("SESSDATA=value\r\nX-Evil: injected").is_none());
    }

    #[test]
    fn parse_flexible_accepts_header_prefixed_and_json_formats() {
        let plain = CookieCredential::parse_flexible("a=1; b=2").unwrap();
        assert_eq!(plain.as_str(), "a=1; b=2");

        let prefixed =
            CookieCredential::parse_flexible("Cookie: SESSDATA=abc; bili_jct=xyz").unwrap();
        assert_eq!(prefixed.as_str(), "SESSDATA=abc; bili_jct=xyz");

        let json =
            CookieCredential::parse_flexible(r#"{"SESSDATA": "abc", "DedeUserID": 42}"#).unwrap();
        assert_eq!(
            cookie_value(json.as_str(), "SESSDATA").as_deref(),
            Some("abc")
        );
        assert_eq!(
            cookie_value(json.as_str(), "DedeUserID").as_deref(),
            Some("42")
        );

        assert!(CookieCredential::parse_flexible("   ").is_err());
        assert!(CookieCredential::parse_flexible("{invalid").is_err());
        // Fullwidth colon straddles byte index 7; must not panic on UTF-8 boundaries.
        let fullwidth = CookieCredential::parse_flexible("Cookie：SESSDATA=secret").unwrap();
        assert_eq!(fullwidth.as_str(), "Cookie：SESSDATA=secret");
        let cjk = CookieCredential::parse_flexible("餅乾=1; SESSDATA=secret").unwrap();
        assert_eq!(cjk.as_str(), "餅乾=1; SESSDATA=secret");
    }

    #[test]
    fn assess_cookie_for_platform_checks_required_and_any_markers() {
        assert_eq!(
            assess_cookie_for_platform(PlatformId::Bilibili, None),
            CredentialStatus::Absent
        );
        assert_eq!(
            assess_cookie_for_platform(PlatformId::Bilibili, Some("bili_jct=only")),
            CredentialStatus::Incomplete
        );
        assert_eq!(
            assess_cookie_for_platform(PlatformId::Bilibili, Some("SESSDATA=ok")),
            CredentialStatus::Present
        );
        assert_eq!(
            assess_cookie_for_platform(PlatformId::WeixinChannels, Some("hy_user=u; hy_token=t")),
            CredentialStatus::Present
        );
        assert_eq!(
            assess_cookie_for_platform(PlatformId::WeixinChannels, Some("hy_user=u")),
            CredentialStatus::Incomplete
        );
    }
}
