//! Extract and normalize Kuaishou share URLs and photo/video identifiers.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:www|v|live|v\.m|[a-z0-9]+\.m)\.(?:kuaishou|chenzhongtech)\.com/[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant Kuaishou regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if is_allowed_kuaishou_host(&url) && url.path().len() > 1 {
            return Ok(url);
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn is_short_link(url: &Url) -> bool {
    url.host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case("v.kuaishou.com"))
        || url.path().starts_with("/f/")
}

pub(super) fn is_allowed_kuaishou_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            let h = host.to_ascii_lowercase();
            h == "kuaishou.com"
                || h.ends_with(".kuaishou.com")
                || h == "chenzhongtech.com"
                || h.ends_with(".chenzhongtech.com")
        })
}

pub(super) fn extract_photo_id(url: &Url) -> Option<String> {
    for (key, value) in url.query_pairs() {
        if matches!(
            key.as_ref(),
            "photoId" | "vid" | "id" | "modal_id" | "v" | "s" | "pid"
        ) {
            let trimmed = value.trim();
            if !trimmed.is_empty()
                && trimmed
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                return Some(trimmed.to_owned());
            }
        }
    }
    let last = url
        .path()
        .trim_matches('/')
        .split('/')
        .next_back()?
        .strip_suffix(".html")
        .unwrap_or_else(|| {
            url.path()
                .trim_matches('/')
                .split('/')
                .next_back()
                .unwrap_or("")
        });
    if !last.is_empty()
        && last
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        Some(last.to_owned())
    } else {
        None
    }
}
