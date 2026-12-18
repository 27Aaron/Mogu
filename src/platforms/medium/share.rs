//! Extract and normalize Medium article URLs and hex post identifiers.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(r#"(?i)https?://(?:[\w-]+\.)?medium\.com/[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#)
            .expect("constant Medium regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if extract_post_id(&url).is_some() {
            url.set_query(None);
            url.set_fragment(None);
            return Ok(url);
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn extract_post_id(url: &Url) -> Option<String> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    if host != "medium.com" && !host.ends_with(".medium.com") {
        return None;
    }
    let segment = url.path().trim_end_matches('/').rsplit('/').next()?;
    static ID_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = ID_RE
        .get_or_init(|| Regex::new(r"(?:^|-)([0-9a-f]{8,12})$").expect("constant Medium ID regex"));
    regex
        .captures(segment)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned())
}
