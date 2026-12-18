//! Extract and normalize Instagram post/reel/share URLs and decode shortcodes.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

const SHORTCODE_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:www\.)?instagram\.com/(?:(?:[A-Za-z0-9._]+/)?(?:p|reel|reels)/[A-Za-z0-9_-]+|share/[A-Za-z0-9_/-]+)[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant Instagram regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if !is_allowed_instagram_host(&url) {
            continue;
        }
        url.set_query(None);
        url.set_fragment(None);
        if is_share_link(&url) || extract_shortcode(&url).is_some() {
            return Ok(url);
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn is_allowed_instagram_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            matches!(
                host.to_ascii_lowercase().as_str(),
                "instagram.com" | "www.instagram.com"
            )
        })
}

pub(super) fn is_share_link(url: &Url) -> bool {
    url.path().starts_with("/share/")
}

pub(super) fn extract_shortcode(url: &Url) -> Option<String> {
    let segments: Vec<&str> = url
        .path()
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    match segments.as_slice() {
        ["p" | "reel" | "reels", code, ..] if !code.is_empty() => Some((*code).to_owned()),
        [_, "p" | "reel" | "reels", code, ..] if !code.is_empty() => Some((*code).to_owned()),
        _ => None,
    }
}

/// Decodes an Instagram shortcode into its numeric media ID.
pub(super) fn shortcode_to_media_id(shortcode: &str) -> Result<u128> {
    let effective = if shortcode.len() > 28 {
        &shortcode[..shortcode.len() - 28]
    } else {
        shortcode
    };
    if effective.is_empty() || effective.len() > 21 {
        return Err(Error::UnsupportedUrl);
    }
    let mut id: u128 = 0;
    for byte in effective.bytes() {
        let digit = SHORTCODE_ALPHABET
            .iter()
            .position(|&c| c == byte)
            .ok_or(Error::UnsupportedUrl)? as u128;
        id = id
            .checked_mul(64)
            .and_then(|v| v.checked_add(digit))
            .ok_or(Error::UnsupportedUrl)?;
    }
    Ok(id)
}
