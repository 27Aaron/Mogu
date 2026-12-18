//! Extract and normalize Facebook video and reel URLs.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

const RESERVED_KEYS: &[&str] = &["v"];

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:(?:www|m|mbasic|web)\.)?(?:facebook\.com|fb\.watch)/[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant Facebook regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if is_supported_facebook_url(&url) {
            keep_only_query_keys(&mut url, RESERVED_KEYS);
            return Ok(url);
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn is_supported_facebook_url(url: &Url) -> bool {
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
    if host == "fb.watch" {
        return url.path().trim_matches('/').len() >= 3;
    }
    if !matches!(
        host.as_str(),
        "facebook.com"
            | "www.facebook.com"
            | "m.facebook.com"
            | "mbasic.facebook.com"
            | "web.facebook.com"
    ) {
        return false;
    }
    let path = url.path();
    if path.starts_with("/watch") {
        return url
            .query_pairs()
            .any(|(k, v)| k == "v" && !v.trim().is_empty());
    }
    if path.starts_with("/share/v/") || path.starts_with("/share/r/") {
        return path.len() > "/share/v/".len();
    }
    if path.starts_with("/reel/") {
        return path.len() > "/reel/".len();
    }
    path.contains("/videos/") && !path.ends_with("/videos/")
}

fn keep_only_query_keys(url: &mut Url, keys: &[&str]) {
    url.set_fragment(None);
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| keys.iter().any(|allowed| k.eq_ignore_ascii_case(allowed)))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    url.set_query(None);
    if !kept.is_empty() {
        let mut pairs = url.query_pairs_mut();
        for (k, v) in kept {
            pairs.append_pair(&k, &v);
        }
    }
}
