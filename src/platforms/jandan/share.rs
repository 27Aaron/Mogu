//! Extract and normalize Jandan post URLs.

use std::sync::OnceLock;

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

const ARTICLE_HOST: &str = "jandan.net";
const ARTICLE_HOST_WWW: &str = "www.jandan.net";
const MAX_POST_ID_LEN: usize = 20;

pub(super) struct NormalizedShareUrl {
    pub(super) post_id: String,
    pub(super) canonical_url: Url,
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    static URL_PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = URL_PATTERN.get_or_init(|| {
        Regex::new(r"(?i)(?:https?://)?(?:www\.)?jandan\.net/(?:t|p)/\d+")
            .expect("constant Jandan URL regex must compile")
    });

    for matched in pattern.find_iter(input) {
        if is_embedded_match(input, matched.start()) || has_identifier_suffix(input, matched.end())
        {
            continue;
        }
        let candidate = trim_url_candidate(matched.as_str());
        let candidate = with_default_scheme(candidate);
        let Ok(url) = Url::parse(&candidate) else {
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
    let segments = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    let (section, id) = match segments.as_slice() {
        [section @ ("t" | "p"), id] => (*section, *id),
        _ => return Err(Error::UnsupportedUrl),
    };
    if id.is_empty() || id.len() > MAX_POST_ID_LEN || !id.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(Error::UnsupportedUrl);
    }
    let numeric = id.parse::<u64>().map_err(|_| Error::UnsupportedUrl)?;
    let post_id = numeric.to_string();
    let canonical_url = Url::parse(&format!("https://{ARTICLE_HOST}/{section}/{post_id}"))
        .expect("validated Jandan post id always creates a URL");
    Ok(NormalizedShareUrl {
        post_id,
        canonical_url,
    })
}

fn with_default_scheme(candidate: &str) -> String {
    if candidate
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
        || candidate
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
    {
        candidate.to_owned()
    } else {
        format!("https://{candidate}")
    }
}

/// Rejects a match that is actually the tail of another host or identifier.
fn is_embedded_match(input: &str, start: usize) -> bool {
    input[..start]
        .chars()
        .next_back()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | '/'))
}

/// Rejects a numeric id immediately followed by more identifier characters.
fn has_identifier_suffix(input: &str, end: usize) -> bool {
    input[end..]
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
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
    if host.ends_with('.')
        || !(host.eq_ignore_ascii_case(ARTICLE_HOST) || host.eq_ignore_ascii_case(ARTICLE_HOST_WWW))
    {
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

/// True when `url` is an HTTPS Jandan article page on a reviewed host.
pub(super) fn is_article_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            !host.ends_with('.')
                && (host.eq_ignore_ascii_case(ARTICLE_HOST)
                    || host.eq_ignore_ascii_case(ARTICLE_HOST_WWW))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_hosts_do_not_extract_as_jandan() {
        assert!(matches!(
            extract_share_url("https://eviljandan.net/p/124561"),
            Err(Error::UnsupportedUrl)
        ));
        assert!(matches!(
            extract_share_url("https://not-jandan.net/p/124561"),
            Err(Error::UnsupportedUrl)
        ));
    }

    #[test]
    fn rejects_identifiers_glued_to_extra_characters() {
        assert!(matches!(
            extract_share_url("https://jandan.net/p/124561abc"),
            Err(Error::UnsupportedUrl)
        ));
    }

    #[test]
    fn accepts_schemeless_article_links() {
        assert_eq!(
            extract_share_url("看看 jandan.net/p/124561。")
                .unwrap()
                .as_str(),
            "https://jandan.net/p/124561"
        );
    }
}
