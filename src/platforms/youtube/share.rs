//! Extract and normalize YouTube video, shorts, and music URLs.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

const RESERVED_KEYS: &[&str] = &["v", "list", "index"];

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:(?:www|m|music)\.)?(?:youtube\.com|youtu\.be)/[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant YouTube regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if let Some(mut normalized) = normalize_youtube_url(url)? {
            keep_only_query_keys(&mut normalized, RESERVED_KEYS);
            return Ok(normalized);
        }
    }
    Err(Error::UnsupportedUrl)
}

fn normalize_youtube_url(mut url: Url) -> Result<Option<Url>> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return Ok(None);
    }
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
        return Ok(None);
    };

    if host == "youtu.be" {
        let id = url.path().trim_matches('/').split('/').next().unwrap_or("");
        if id.is_empty() || id.starts_with('@') {
            return Ok(None);
        }
        return Ok(Some(url));
    }

    if !matches!(
        host.as_str(),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com"
    ) {
        return Ok(None);
    }

    let supported = {
        let path = url.path();
        if path.starts_with("/live") {
            return Err(Error::UnsupportedContent("不支援 YouTube 直播串流".into()));
        }
        if path == "/" || path.starts_with("/post") || path.starts_with("/@") {
            return Ok(None);
        }
        if path.starts_with("/watch") {
            url.query_pairs()
                .any(|(k, v)| k == "v" && !v.trim().is_empty())
        } else if let Some(rest) = path
            .strip_prefix("/shorts/")
            .or_else(|| path.strip_prefix("/embed/"))
            .or_else(|| path.strip_prefix("/v/"))
        {
            !rest.trim_matches('/').is_empty()
        } else {
            false
        }
    };

    if supported && host == "m.youtube.com" {
        let _ = url.set_host(Some("www.youtube.com"));
    }

    Ok(supported.then_some(url))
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
