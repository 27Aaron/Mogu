//! Extract and normalize Pipix share URLs.

use std::sync::OnceLock;

use regex::Regex;
use url::Url;

use crate::{
    Error, Result,
    platforms::util::{has_identifier_suffix, is_embedded_match, with_default_scheme},
    url::trim_url_candidate,
};

const PAGE_HOST: &str = "h5.pipix.com";
const MAX_ITEM_ID_LEN: usize = 20;
const MAX_SHORT_CODE_LEN: usize = 64;

pub(super) enum ShareTarget {
    // `canonical_url` is always the `/ppx/item/<id>` page, also when the input
    // was the `/item/<id>` landing page of a short link (same item).
    Item { post_id: String, canonical_url: Url },
    Short { url: Url },
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    static URL_PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = URL_PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:https?://)?h5\.pipix\.com/(?:s/[A-Za-z0-9_-]+/?|(?:ppx/)?item/\d+/?)(?:\?[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*)?"#,
        )
        .expect("constant Pipix URL regex must compile")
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
        if let Ok(target) = normalize_share_url(&url) {
            return Ok(match target {
                ShareTarget::Item { canonical_url, .. } => canonical_url,
                ShareTarget::Short { url } => url,
            });
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn normalize_share_url(url: &Url) -> Result<ShareTarget> {
    let url = normalize_https_url(url)?;
    match path_segments(&url).as_slice() {
        // `/item/<id>` is the page short links land on. It renders the same
        // item client-side, so it is accepted as that item's canonical page.
        ["ppx", "item", id] | ["item", id] => item_target(id),
        ["s", code] => short_target(code),
        _ => Err(Error::UnsupportedUrl),
    }
}

/// Returns the non-empty segments of the URL path.
fn path_segments(url: &Url) -> Vec<&str> {
    url.path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

/// Returns the server-rendered page of a short-link landing page. The landing
/// page (`/item/<id>`) carries no `RENDER_DATA`, so the resolver loads the
/// `/ppx/item/<id>` page instead of reading its body.
pub(super) fn landing_item_url(url: &Url) -> Option<Url> {
    if !is_page_host(url) {
        return None;
    }
    match path_segments(url).as_slice() {
        // Only the landing shape is swapped; `/ppx/item/<id>` is read as is.
        ["item", id] => match item_target(id).ok()? {
            ShareTarget::Item { canonical_url, .. } => Some(canonical_url),
            ShareTarget::Short { .. } => None,
        },
        _ => None,
    }
}

fn item_target(raw_id: &str) -> Result<ShareTarget> {
    if raw_id.is_empty()
        || raw_id.len() > MAX_ITEM_ID_LEN
        || !raw_id.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(Error::UnsupportedUrl);
    }
    let numeric = raw_id.parse::<u64>().map_err(|_| Error::UnsupportedUrl)?;
    let post_id = numeric.to_string();
    let canonical_url = Url::parse(&format!("https://{PAGE_HOST}/ppx/item/{post_id}"))
        .expect("validated Pipix item id always creates a URL");
    Ok(ShareTarget::Item {
        post_id,
        canonical_url,
    })
}

fn short_target(code: &str) -> Result<ShareTarget> {
    if code.is_empty()
        || code.len() > MAX_SHORT_CODE_LEN
        || !code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(Error::UnsupportedUrl);
    }
    let url = Url::parse(&format!("https://{PAGE_HOST}/s/{code}"))
        .expect("validated Pipix short code always creates a URL");
    Ok(ShareTarget::Short { url })
}

/// Rejects a match that is actually the tail of another host or identifier.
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
    if host.ends_with('.') || !host.eq_ignore_ascii_case(PAGE_HOST) {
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

/// True when `url` is an HTTPS Pipix page on the reviewed host.
pub(super) fn is_page_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url
            .host_str()
            .is_some_and(|host| !host.ends_with('.') && host.eq_ignore_ascii_case(PAGE_HOST))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_hosts_do_not_extract_as_pipix() {
        assert!(matches!(
            extract_share_url("https://evilpipix.com/s/abc"),
            Err(Error::UnsupportedUrl)
        ));
        assert!(matches!(
            extract_share_url("https://h5.pipix.com.evil.test/ppx/item/123"),
            Err(Error::UnsupportedUrl)
        ));
    }

    #[test]
    fn rejects_identifiers_glued_to_extra_characters() {
        assert!(matches!(
            extract_share_url("https://h5.pipix.com/ppx/item/123abc"),
            Err(Error::UnsupportedUrl)
        ));
    }

    #[test]
    fn accepts_schemeless_short_links() {
        assert_eq!(
            extract_share_url("看看 h5.pipix.com/s/AbC_-123。")
                .unwrap()
                .as_str(),
            "https://h5.pipix.com/s/AbC_-123"
        );
    }
}
