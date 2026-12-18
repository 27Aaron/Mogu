//! Extract and normalize Douban group topic URLs and short links.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:(?:www|m)\.)?(?:douban\.com/(?:(?:group/)?topic/\d+|doubanapp/dispatch)|douc\.cc/[A-Za-z0-9]+)[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant Douban regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if is_short_link(&url) {
            return Ok(url);
        }
        if let Some(topic_id) = extract_topic_id(&url) {
            return Url::parse(&format!("https://www.douban.com/group/topic/{topic_id}/"))
                .map_err(|_| Error::UnsupportedUrl);
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn is_short_link(url: &Url) -> bool {
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    host == "douc.cc"
        || (matches!(
            host.as_str(),
            "douban.com" | "www.douban.com" | "m.douban.com"
        ) && url.path().starts_with("/doubanapp/dispatch"))
}

pub(super) fn is_allowed_redirect_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            let h = host.to_ascii_lowercase();
            h == "douc.cc" || h == "douban.com" || h.ends_with(".douban.com")
        })
}

pub(super) fn extract_topic_id(url: &Url) -> Option<String> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    if !matches!(
        host.as_str(),
        "douban.com" | "www.douban.com" | "m.douban.com"
    ) {
        return None;
    }
    let segments: Vec<&str> = url
        .path()
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let id = match segments.as_slice() {
        ["group", "topic", id, ..] => *id,
        ["topic", id, ..] => *id,
        _ => return None,
    };
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_owned())
}
