//! Extract and normalize WeChat Official Account article URLs.

use std::{collections::HashMap, sync::OnceLock};

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

const ARTICLE_HOST: &str = "mp.weixin.qq.com";

/// Query keys preserved because they identify a reproducible article.
const ARTICLE_QUERY_KEYS: [&str; 4] = ["__biz", "mid", "idx", "sn"];

const MAX_PATH_TOKEN_LEN: usize = 256;
const MIN_PATH_TOKEN_LEN: usize = 4;

pub(super) struct NormalizedShareUrl {
    pub(super) post_id: String,
    pub(super) canonical_url: Url,
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    static URL_PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = URL_PATTERN.get_or_init(|| {
        Regex::new(r#"(?i)https?://mp\.weixin\.qq\.com/s(?:[/?#][^\s<>\"']*)?"#)
            .expect("constant article URL regex must compile")
    });

    for matched in pattern.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(url) = Url::parse(candidate) else {
            continue;
        };
        if let Ok(normalized) = normalize_share_url(&url) {
            return Ok(normalized.canonical_url);
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn normalize_share_url(url: &Url) -> Result<NormalizedShareUrl> {
    let url = normalize_https_url(url)?;

    if let Some(token) = url.path().strip_prefix("/s/") {
        return normalize_path_token(&url, token);
    }
    if url.path() == "/s" {
        return normalize_query_article(&url);
    }
    Err(Error::UnsupportedUrl)
}

/// Validates the authority and upgrades `http` to HTTPS.
fn normalize_https_url(url: &Url) -> Result<Url> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Error::UnsupportedUrl);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::UnsupportedUrl);
    }
    // Only the default HTTPS port is accepted.
    if url.port().is_some_and(|port| port != 443) {
        return Err(Error::UnsupportedUrl);
    }
    let host = url.host_str().ok_or(Error::UnsupportedUrl)?;
    if host.ends_with('.') || !host.eq_ignore_ascii_case(ARTICLE_HOST) {
        return Err(Error::UnsupportedUrl);
    }

    let mut normalized = url.clone();
    if normalized.scheme() != "https" {
        normalized
            .set_scheme("https")
            .map_err(|_| Error::UnsupportedUrl)?;
    }
    normalized.set_fragment(None);
    Ok(normalized)
}

fn normalize_path_token(url: &Url, token: &str) -> Result<NormalizedShareUrl> {
    if token.contains('/')
        || !(MIN_PATH_TOKEN_LEN..=MAX_PATH_TOKEN_LEN).contains(&token.len())
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(Error::UnsupportedUrl);
    }

    // The token alone identifies the article; drop any tracking query.
    let mut canonical_url = url.clone();
    canonical_url.set_query(None);
    Ok(NormalizedShareUrl {
        post_id: token.to_owned(),
        canonical_url,
    })
}

fn normalize_query_article(url: &Url) -> Result<NormalizedShareUrl> {
    if url.query().is_none() {
        return Err(Error::UnsupportedUrl);
    }

    let mut values: HashMap<&'static str, String> = HashMap::new();
    for (key, value) in url.query_pairs() {
        let Some(name) = ARTICLE_QUERY_KEYS
            .iter()
            .find(|name| key.eq_ignore_ascii_case(name))
        else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if values.insert(*name, value.to_owned()).is_some() {
            return Err(Error::UnsupportedUrl);
        }
    }

    if !values.contains_key("__biz") || !(values.contains_key("mid") || values.contains_key("sn")) {
        return Err(Error::UnsupportedUrl);
    }

    let mut canonical_url = url.clone();
    canonical_url.set_query(None);
    {
        let mut pairs = canonical_url.query_pairs_mut();
        for key in ARTICLE_QUERY_KEYS {
            if let Some(value) = values.get(key) {
                pairs.append_pair(key, value);
            }
        }
    }

    let post_id = derive_post_id(None, values.get("sn"), values.get("mid"), &canonical_url);
    Ok(NormalizedShareUrl {
        post_id,
        canonical_url,
    })
}

/// Chooses a stable post identifier: path token, then `sn`, then `mid`, then a
/// hash of the canonical URL.
fn derive_post_id(
    path_token: Option<&str>,
    sn: Option<&String>,
    mid: Option<&String>,
    canonical_url: &Url,
) -> String {
    path_token
        .map(str::to_owned)
        .or_else(|| sn.cloned())
        .or_else(|| mid.cloned())
        .unwrap_or_else(|| stable_url_hash(canonical_url))
}

/// FNV-1a 64-bit; stable across builds and independent of the standard
/// library's unspecified hasher.
fn stable_url_hash(url: &Url) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in url.as_str().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// True when `url` is an HTTPS article URL on the reviewed host.
pub(super) fn is_article_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url
            .host_str()
            .is_some_and(|host| !host.ends_with('.') && host.eq_ignore_ascii_case(ARTICLE_HOST))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_stable_hash_for_urls_without_identifiers() {
        let url = Url::parse("https://mp.weixin.qq.com/s?__biz=abc").unwrap();
        let first = stable_url_hash(&url);
        assert_eq!(first, stable_url_hash(&url));
        assert_eq!(first.len(), 16);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(
            derive_post_id(None, None, None, &url),
            stable_url_hash(&url)
        );
    }

    #[test]
    fn derives_post_id_in_documented_order() {
        let url = Url::parse("https://mp.weixin.qq.com/s?__biz=abc&mid=1&sn=deadbeef").unwrap();
        let sn = "deadbeef".to_owned();
        let mid = "1".to_owned();

        assert_eq!(
            derive_post_id(Some("token"), Some(&sn), Some(&mid), &url),
            "token"
        );
        assert_eq!(
            derive_post_id(None, Some(&sn), Some(&mid), &url),
            "deadbeef"
        );
        assert_eq!(derive_post_id(None, None, Some(&mid), &url), "1");
        assert_eq!(
            derive_post_id(None, None, None, &url),
            stable_url_hash(&url)
        );
    }
}
