use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:[a-z0-9-]+\.)?xiaoheihe\.cn/(?:v3|app)/bbs/(?:app|link)/[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant Xiaoheihe regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if !is_allowed_xiaoheihe_host(&url) {
            continue;
        }
        if is_api_redirect_host(&url) || extract_link_id(&url).is_some() {
            url.set_fragment(None);
            return Ok(url);
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn is_allowed_xiaoheihe_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            let h = host.to_ascii_lowercase();
            h == "xiaoheihe.cn" || h.ends_with(".xiaoheihe.cn")
        })
}

pub(super) fn is_api_redirect_host(url: &Url) -> bool {
    url.host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case("api.xiaoheihe.cn"))
}

pub(super) fn extract_link_id(url: &Url) -> Option<String> {
    for (k, v) in url.query_pairs() {
        let trimmed = v.trim();
        if k == "link_id" && is_valid_link_id(trimmed) {
            return Some(trimmed.to_owned());
        }
    }
    let segments: Vec<&str> = url
        .path()
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    for pair in segments.windows(2) {
        if pair[0] == "link" && is_valid_link_id(pair[1]) {
            return Some(pair[1].to_owned());
        }
    }
    None
}

fn is_valid_link_id(candidate: &str) -> bool {
    !candidate.is_empty()
        && candidate.len() <= 64
        && candidate
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
