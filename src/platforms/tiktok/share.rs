//! Extract and normalize TikTok video, photo, and short share URLs.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:(?:www|m|vt|vm)\.)?tiktok\.com/[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant TikTok regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if !is_allowed_tiktok_host(&url) {
            continue;
        }
        let path = url.path();
        if path == "/" || path.starts_with("/share/user") || path.starts_with("/qishui") {
            continue;
        }
        if is_short_link(&url) || extract_item_id(&url).is_some() {
            url.set_fragment(None);
            if !is_short_link(&url) {
                url.set_query(None);
            }
            return Ok(url);
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn is_allowed_tiktok_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            let h = host.to_ascii_lowercase();
            h == "tiktok.com" || h.ends_with(".tiktok.com")
        })
}

pub(super) fn is_short_link(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        let h = host.to_ascii_lowercase();
        matches!(h.as_str(), "vt.tiktok.com" | "vm.tiktok.com")
    }) || url.path().starts_with("/t/")
}

pub(super) fn extract_item_id(url: &Url) -> Option<String> {
    static ITEM_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = ITEM_RE.get_or_init(|| {
        Regex::new(r"/(?:video|photo)/(\d+)").expect("constant TikTok item regex must compile")
    });
    if let Some(caps) = regex.captures(url.path()) {
        return Some(caps.get(1)?.as_str().to_owned());
    }
    // Mobile `/v/<id>.html` links.
    if let Some(rest) = url.path().strip_prefix("/v/") {
        let id = rest.trim_end_matches(".html").trim_matches('/');
        if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
            return Some(id.to_owned());
        }
    }
    None
}
