//! Validated cookie credentials, QR login types, and private dotenv persistence.

mod qr;

pub use qr::{
    PLATFORM_AUTH_SPECS, PlatformAuthSpec, QrLoginMode, QrPayload, QrPollStatus, platform_auth_spec,
};

use std::{
    ffi::OsString,
    fs::OpenOptions,
    io::{self, Read, Write},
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

/// Upserts a quoted dotenv assignment, creating its parent and file as needed.
pub fn upsert_dotenv_var(path: &Path, key: &str, value: &str) -> io::Result<()> {
    validate_dotenv_input(key, value)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    let existing = read_dotenv_if_present_and_safe(path)?.unwrap_or_default();

    let escaped = escape_dotenv_value(value);
    let line = format!("{key}={escaped}");
    let mut replaced = false;
    let mut out = String::new();
    let lines: Vec<&str> = existing.lines().collect();
    let mut idx = 0;
    while idx < lines.len() {
        if line_assigns_key(lines[idx], key) {
            let next_idx = assignment_end_line(&lines, idx);
            // Keep only the first active assignment.
            if !replaced {
                out.push_str(&line);
                out.push('\n');
                replaced = true;
            }
            idx = next_idx;
        } else {
            out.push_str(lines[idx]);
            out.push('\n');
            idx += 1;
        }
    }
    if !replaced {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&line);
        out.push('\n');
    }
    write_private_file(path, out.as_bytes())
}

/// Removes every active assignment for `key` from a dotenv file.
pub fn remove_dotenv_var(path: &Path, key: &str) -> io::Result<bool> {
    validate_dotenv_key(key)?;
    let Some(existing) = read_dotenv_if_present_and_safe(path)? else {
        return Ok(false);
    };
    let mut removed = false;
    let mut out = String::new();
    let lines: Vec<&str> = existing.lines().collect();
    let mut idx = 0;
    while idx < lines.len() {
        if line_assigns_key(lines[idx], key) {
            removed = true;
            idx = assignment_end_line(&lines, idx);
            continue;
        }
        out.push_str(lines[idx]);
        out.push('\n');
        idx += 1;
    }
    if removed {
        write_private_file(path, out.as_bytes())?;
    }
    Ok(removed)
}

/// Returns the exclusive line index after an assignment starting at `start`,
/// spanning continuation lines when the value opens a multiline quoted string.
fn assignment_end_line(lines: &[&str], start: usize) -> usize {
    let Some((_, rhs)) = lines[start].split_once('=') else {
        return start + 1;
    };
    let rhs = rhs.trim_start();
    let Some(quote) = rhs.bytes().next().filter(|b| matches!(b, b'"' | b'\'')) else {
        return start + 1;
    };
    let allow_escape = quote == b'"';
    let mut segment = &rhs[1..];
    let mut idx = start;
    loop {
        if has_closing_quote(segment, quote, allow_escape) {
            return idx + 1;
        }
        idx += 1;
        if idx >= lines.len() {
            return lines.len();
        }
        segment = lines[idx];
    }
}

fn has_closing_quote(segment: &str, quote: u8, allow_escape: bool) -> bool {
    let bytes = segment.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if allow_escape && bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return true;
        }
        i += 1;
    }
    false
}

fn escape_dotenv_value(value: &str) -> String {
    // Quoting preserves cookie separators and whitespace.
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '$' => escaped.push_str("\\$"),
            '\n' => escaped.push_str("\\n"),
            _ => escaped.push(character),
        }
    }
    escaped.push('"');
    escaped
}

fn line_assigns_key(line: &str, key: &str) -> bool {
    // Editors add a UTF-8 BOM to the first line; dotenv loaders strip it, so a
    // BOM-prefixed assignment is live and must be recognised like any other.
    let mut assignment = line
        .trim_start()
        .strip_prefix('\u{feff}')
        .unwrap_or(line.trim_start())
        .trim_start();
    if assignment.starts_with('#') {
        return false;
    }
    if let Some(after_export) = assignment.strip_prefix("export")
        && after_export
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_whitespace)
    {
        assignment = after_export.trim_start();
    }
    assignment
        .split_once('=')
        .is_some_and(|(candidate, _)| candidate.trim_end() == key)
}

fn validate_dotenv_input(key: &str, value: &str) -> io::Result<()> {
    validate_dotenv_key(key)?;
    if value.bytes().any(|byte| matches!(byte, b'\0' | b'\r')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::t("auth.dotenv.invalid_value"),
        ));
    }
    Ok(())
}

fn validate_dotenv_key(key: &str) -> io::Result<()> {
    let mut bytes = key.bytes();
    let valid = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.'));
    if valid {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::t("auth.dotenv.invalid_key"),
        ))
    }
}

/// Opens `path` without following symlinks and reads it if it is a safe regular file.
fn read_dotenv_if_present_and_safe(path: &Path) -> io::Result<Option<String>> {
    #[cfg(not(unix))]
    {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::i18n::t("auth.dotenv.not_regular_file"),
            ));
        }
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW);

    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::i18n::t("auth.dotenv.not_regular_file"),
            ));
        }
        Err(error) => return Err(error),
    };

    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::t("auth.dotenv.not_regular_file"),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::i18n::t("auth.dotenv.multi_hardlink"),
            ));
        }
    }

    let mut contents = String::new();
    file.read_to_string(&mut contents)?;
    Ok(Some(contents))
}

/// Replaces `path` atomically with a private file holding `contents`.
///
/// The contents are written to a new `0600` sibling and renamed over `path`,
/// so a crash, a full disk, or a killed process between two writes can never
/// leave a truncated file behind. The credentials file holds every login at
/// once, which makes that guarantee load-bearing.
pub fn write_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::i18n::t("auth.dotenv.not_file_path"),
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
    fn upsert_and_remove_dotenv_var() {
        let dir = std::env::temp_dir().join(format!("mogu-auth-{}", uuid::Uuid::new_v4()));
        let path = dir.join(".env.local");
        fs::create_dir_all(&dir).unwrap();

        upsert_dotenv_var(&path, "BILIBILI_COOKIE", "SESSDATA=one").unwrap();
        let first = fs::read_to_string(&path).unwrap();
        assert!(first.contains("BILIBILI_COOKIE="));
        assert!(first.contains("SESSDATA=one"));

        upsert_dotenv_var(&path, "BILIBILI_COOKIE", "SESSDATA=two; bili_jct=x").unwrap();
        let second = fs::read_to_string(&path).unwrap();
        assert!(second.contains("SESSDATA=two"));
        assert_eq!(second.matches("BILIBILI_COOKIE=").count(), 1);

        assert!(remove_dotenv_var(&path, "BILIBILI_COOKIE").unwrap());
        let third = fs::read_to_string(&path).unwrap();
        assert!(!third.contains("BILIBILI_COOKIE"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dotenv_upsert_round_trips_special_characters_and_collapses_duplicates() {
        let dir = std::env::temp_dir().join(format!("mogu-auth-{}", uuid::Uuid::new_v4()));
        let path = dir.join(".env.local");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &path,
            "export BILIBILI_COOKIE=old\n  BILIBILI_COOKIE = stale\n# BILIBILI_COOKIE=comment\n",
        )
        .unwrap();

        let expected = "SESSDATA=a$b; note=\"quoted\"; path=C:\\tmp\nnext";
        upsert_dotenv_var(&path, "BILIBILI_COOKIE", expected).unwrap();
        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(
            contents
                .lines()
                .filter(|line| line_assigns_key(line, "BILIBILI_COOKIE"))
                .count(),
            1
        );
        assert!(contents.contains("# BILIBILI_COOKIE=comment"));

        let parsed: Vec<_> = dotenvy::from_path_iter(&path)
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        assert_eq!(
            parsed
                .iter()
                .find(|(key, _)| key == "BILIBILI_COOKIE")
                .map(|(_, value)| value.as_str()),
            Some(expected)
        );

        #[cfg(unix)]
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dotenv_helpers_recognize_a_bom_prefixed_assignment() {
        let dir = std::env::temp_dir().join(format!("mogu-auth-{}", uuid::Uuid::new_v4()));
        let path = dir.join(".env.local");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &path,
            "\u{feff}BILIBILI_COOKIE=OLD_COOKIE\nYUANBAO_COOKIE=keep\n",
        )
        .unwrap();

        // Unrecognised, the first line would survive and win at load time.
        upsert_dotenv_var(&path, "BILIBILI_COOKIE", "SESSDATA=new").unwrap();
        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(contents.matches("BILIBILI_COOKIE=").count(), 1);
        assert!(!contents.contains("OLD_COOKIE"));
        let parsed: Vec<_> = dotenvy::from_path_iter(&path)
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        assert_eq!(
            parsed,
            [
                ("BILIBILI_COOKIE".to_owned(), "SESSDATA=new".to_owned()),
                ("YUANBAO_COOKIE".to_owned(), "keep".to_owned()),
            ]
        );

        assert!(remove_dotenv_var(&path, "BILIBILI_COOKIE").unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "YUANBAO_COOKIE=keep\n");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dotenv_updates_replace_the_file_without_leaving_temporaries() {
        let dir = std::env::temp_dir().join(format!("mogu-auth-{}", uuid::Uuid::new_v4()));
        let path = dir.join(".env.local");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "OUTPUT_DIR=./out\nBILIBILI_COOKIE=old\n").unwrap();

        upsert_dotenv_var(&path, "BILIBILI_COOKIE", "SESSDATA=new").unwrap();

        // Every other variable survives the replacement.
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .starts_with("OUTPUT_DIR=./out\n")
        );
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, [std::ffi::OsString::from(".env.local")]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dotenv_helpers_reject_invalid_inputs() {
        let dir = std::env::temp_dir().join(format!("mogu-auth-{}", uuid::Uuid::new_v4()));
        let path = dir.join(".env.local");
        assert_eq!(
            upsert_dotenv_var(&path, "BAD\nKEY", "value")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            upsert_dotenv_var(&path, "GOOD_KEY", "bad\rvalue")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn dotenv_helpers_reject_links_without_touching_the_target() {
        let dir = std::env::temp_dir().join(format!("mogu-auth-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target");
        let link = dir.join(".env.local");
        fs::write(&target, "KEEP=original\n").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert_eq!(
            upsert_dotenv_var(&link, "BILIBILI_COOKIE", "SESSDATA=secret")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "KEEP=original\n");

        fs::remove_file(&link).unwrap();
        fs::hard_link(&target, &link).unwrap();
        assert_eq!(
            remove_dotenv_var(&link, "KEEP").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "KEEP=original\n");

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

    #[test]
    fn dotenv_upsert_and_remove_handle_multiline_quoted_values() {
        let dir = std::env::temp_dir().join(format!("mogu-auth-ml-{}", uuid::Uuid::new_v4()));
        let path = dir.join(".env.local");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &path,
            "OUTPUT_DIR=./out\nBILIBILI_COOKIE=\"line1\nSESSDATA=secret_line2\"\nYUANBAO_COOKIE=keep\n",
        )
        .unwrap();

        assert!(remove_dotenv_var(&path, "BILIBILI_COOKIE").unwrap());
        let after_remove = fs::read_to_string(&path).unwrap();
        assert!(!after_remove.contains("secret_line2"));
        assert!(!after_remove.contains("BILIBILI_COOKIE"));
        let parsed: Vec<_> = dotenvy::from_path_iter(&path)
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        assert_eq!(
            parsed,
            [
                ("OUTPUT_DIR".to_owned(), "./out".to_owned()),
                ("YUANBAO_COOKIE".to_owned(), "keep".to_owned()),
            ]
        );

        fs::write(
            &path,
            "BILIBILI_COOKIE='single\nsecret_line'\nOUTPUT_DIR=./out\n",
        )
        .unwrap();
        upsert_dotenv_var(&path, "BILIBILI_COOKIE", "SESSDATA=fresh").unwrap();
        let after_upsert = fs::read_to_string(&path).unwrap();
        assert!(!after_upsert.contains("secret_line"));
        let parsed: Vec<_> = dotenvy::from_path_iter(&path)
            .unwrap()
            .map(|entry| entry.unwrap())
            .collect();
        assert_eq!(
            parsed,
            [
                ("BILIBILI_COOKIE".to_owned(), "SESSDATA=fresh".to_owned()),
                ("OUTPUT_DIR".to_owned(), "./out".to_owned()),
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
