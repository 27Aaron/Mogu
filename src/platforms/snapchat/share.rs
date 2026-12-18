//! Extract and normalize Snapchat spotlight and user post URLs.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:www\.)?snapchat\.com/(?:@[A-Za-z0-9._-]+(?:/spotlight)?/[A-Za-z0-9_-]+|spotlight/[A-Za-z0-9_-]+)[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant Snapchat regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if is_supported_snapchat_url(&url) {
            url.set_query(None);
            url.set_fragment(None);
            return Ok(url);
        }
    }
    Err(Error::UnsupportedUrl)
}

fn is_supported_snapchat_url(url: &Url) -> bool {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return false;
    }
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    if !matches!(host.as_str(), "snapchat.com" | "www.snapchat.com") {
        return false;
    }
    let segments: Vec<&str> = url
        .path()
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    match segments.as_slice() {
        [user, id] if user.starts_with('@') && user.len() > 1 && !id.is_empty() => true,
        [user, "spotlight", id] if user.starts_with('@') && user.len() > 1 && !id.is_empty() => {
            true
        }
        ["spotlight", id] if !id.is_empty() => true,
        _ => false,
    }
}
