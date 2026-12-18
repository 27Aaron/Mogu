//! Extract and normalize Twitter / X status and article URLs.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TwitterTarget {
    Status(String),
    Article(String),
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:(?:www|mobile)\.)?(?:twitter|x|fixupx|vxtwitter|fxtwitter)\.com/[A-Za-z0-9_]+/(?:status|article)/\d+[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant Twitter regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if parse_target(&url).is_ok() {
            let _ = url.set_host(Some("x.com"));
            url.set_query(None);
            url.set_fragment(None);
            return Ok(url);
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn parse_target(url: &Url) -> Result<TwitterTarget> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return Err(Error::UnsupportedUrl);
    }
    let host = url
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or(Error::UnsupportedUrl)?;
    if !matches!(
        host.as_str(),
        "x.com"
            | "www.x.com"
            | "mobile.x.com"
            | "twitter.com"
            | "www.twitter.com"
            | "mobile.twitter.com"
            | "fixupx.com"
            | "www.fixupx.com"
            | "vxtwitter.com"
            | "www.vxtwitter.com"
            | "fxtwitter.com"
            | "www.fxtwitter.com"
    ) {
        return Err(Error::UnsupportedUrl);
    }
    let segments: Vec<&str> = url
        .path()
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    match segments.as_slice() {
        [_, "status", id, ..] if is_digits(id) => Ok(TwitterTarget::Status((*id).to_owned())),
        [_, "article", id, ..] if is_digits(id) => Ok(TwitterTarget::Article((*id).to_owned())),
        _ => Err(Error::UnsupportedUrl),
    }
}

fn is_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}
