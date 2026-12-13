//! Validated cookie credentials and private dotenv persistence.

use std::{
    ffi::OsString,
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
    sync::Arc,
};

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

    /// Returns the raw Cookie header value.
    pub fn as_str(&self) -> &str {
        &self.raw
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

    let exists = dotenv_path_exists_and_safe(path)?;
    let existing = if exists {
        std::fs::read_to_string(path)?
    } else {
        String::new()
    };

    let escaped = escape_dotenv_value(value);
    let line = format!("{key}={escaped}");
    let mut replaced = false;
    let mut out = String::new();
    for existing_line in existing.lines() {
        if line_assigns_key(existing_line, key) {
            // Keep only the first active assignment.
            if !replaced {
                out.push_str(&line);
                out.push('\n');
                replaced = true;
            }
        } else {
            out.push_str(existing_line);
            out.push('\n');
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
    if !dotenv_path_exists_and_safe(path)? {
        return Ok(false);
    }
    let existing = std::fs::read_to_string(path)?;
    let mut removed = false;
    let mut out = String::new();
    for existing_line in existing.lines() {
        if line_assigns_key(existing_line, key) {
            removed = true;
            continue;
        }
        out.push_str(existing_line);
        out.push('\n');
    }
    if removed {
        write_private_file(path, out.as_bytes())?;
    }
    Ok(removed)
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
            "dotenv 值不可包含 NUL 或歸位字元",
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
            "無效的 dotenv 變數名稱",
        ))
    }
}

fn dotenv_path_exists_and_safe(path: &Path) -> io::Result<bool> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "dotenv 檔案必須是普通檔案",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "dotenv 檔案不可有多個硬連結",
            ));
        }
    }
    Ok(true)
}

/// Replaces `path` atomically with a private file holding `contents`.
///
/// The contents are written to a new `0600` sibling and renamed over `path`,
/// so a crash, a full disk, or a killed process between two writes can never
/// leave a truncated file behind. The credentials file holds every login at
/// once, which makes that guarantee load-bearing.
pub fn write_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "dotenv 路徑必須指向檔案"))?;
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
}
