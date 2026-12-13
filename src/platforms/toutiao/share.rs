//! Extract and normalize Toutiao content URLs.

use std::sync::OnceLock;

use regex::Regex;
use url::Url;

use crate::{
    Error, Result,
    platforms::util::{has_identifier_suffix, is_embedded_match, with_default_scheme},
    url::trim_url_candidate,
};

const HOST: &str = "toutiao.com";
const HOST_WWW: &str = "www.toutiao.com";
const HOST_MOBILE: &str = "m.toutiao.com";
const MAX_ID_LEN: usize = 20;
const MAX_SHORT_CODE_LEN: usize = 64;

#[derive(Clone, Copy)]
pub(super) enum ContentHint {
    Article,
    Video,
    Micro,
}

impl ContentHint {
    pub(super) fn canonical_url(self, id: &str) -> Url {
        let section = match self {
            Self::Article => "article",
            Self::Video => "video",
            Self::Micro => "w",
        };
        Url::parse(&format!("https://{HOST_WWW}/{section}/{id}/"))
            .expect("validated Toutiao id always creates a URL")
    }
}

pub(super) enum ShareTarget {
    Content { id: String, canonical_url: Url },
    Short { url: Url },
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    static URL_PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = URL_PATTERN.get_or_init(|| {
        Regex::new(concat!(
            r#"(?i)(?:https?://)?"#,
            r#"(?:"#,
            r#"(?:www\.|m\.)?toutiao\.com/(?:article|video|w|group|item)/\d+/?"#,
            r#"|(?:www\.|m\.)?toutiao\.com/[ai]\d+/?"#,
            r#"|(?:www\.|m\.)?toutiao\.com/is/[A-Za-z0-9_-]+/?"#,
            r#")"#,
        ))
        .expect("constant Toutiao URL regex must compile")
    });

    for matched in pattern.find_iter(input) {
        // Without the suffix guard an id followed by more identifier
        // characters is accepted truncated, resolving different content.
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
                ShareTarget::Content { canonical_url, .. } => canonical_url,
                ShareTarget::Short { url } => url,
            });
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn normalize_share_url(url: &Url) -> Result<ShareTarget> {
    let url = normalize_https_url(url)?;
    let segments = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    match segments.as_slice() {
        ["is", code] => short_target(code),
        ["article", id] | ["group", id] | ["item", id] => content_target(id, ContentHint::Article),
        ["video", id] => content_target(id, ContentHint::Video),
        ["w", id] => content_target(id, ContentHint::Micro),
        [segment] if segment.starts_with('a') || segment.starts_with('i') => {
            content_target(&segment[1..], ContentHint::Article)
        }
        _ => Err(Error::UnsupportedUrl),
    }
}

fn content_target(raw_id: &str, hint: ContentHint) -> Result<ShareTarget> {
    if raw_id.is_empty()
        || raw_id.len() > MAX_ID_LEN
        || !raw_id.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(Error::UnsupportedUrl);
    }
    let numeric = raw_id.parse::<u64>().map_err(|_| Error::UnsupportedUrl)?;
    let id = numeric.to_string();
    Ok(ShareTarget::Content {
        canonical_url: hint.canonical_url(&id),
        id,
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
    let url = Url::parse(&format!("https://{HOST_WWW}/is/{code}"))
        .expect("validated Toutiao short code always creates a URL");
    Ok(ShareTarget::Short { url })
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
        || !(host.eq_ignore_ascii_case(HOST)
            || host.eq_ignore_ascii_case(HOST_WWW)
            || host.eq_ignore_ascii_case(HOST_MOBILE))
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

/// True when `url` is an HTTPS Toutiao page on a reviewed host.
pub(super) fn is_page_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            !host.ends_with('.')
                && (host.eq_ignore_ascii_case(HOST)
                    || host.eq_ignore_ascii_case(HOST_WWW)
                    || host.eq_ignore_ascii_case(HOST_MOBILE))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_hosts_do_not_extract_as_toutiao() {
        assert!(matches!(
            extract_share_url("https://eviltoutiao.com/article/7714217577257386559"),
            Err(Error::UnsupportedUrl)
        ));
        assert!(matches!(
            extract_share_url("https://toutiao.com.evil.test/article/7714217577257386559"),
            Err(Error::UnsupportedUrl)
        ));
    }

    #[test]
    fn accepts_schemeless_article_links() {
        assert_eq!(
            extract_share_url("看看 toutiao.com/article/7714217577257386559。")
                .unwrap()
                .as_str(),
            "https://www.toutiao.com/article/7714217577257386559/"
        );
    }

    #[test]
    fn rejects_identifiers_glued_to_extra_characters() {
        // Each of these would otherwise be accepted as article `...86559`.
        for raw in [
            "https://www.toutiao.com/article/7714217577257386559abc",
            "https://www.toutiao.com/a7714217577257386559x",
            "https://m.toutiao.com/group/7714217577257386559-1",
        ] {
            assert!(
                matches!(extract_share_url(raw), Err(Error::UnsupportedUrl)),
                "expected rejection for {raw}"
            );
        }
        // A query or trailing slash after the id stays supported.
        assert_eq!(
            extract_share_url("https://www.toutiao.com/article/7714217577257386559?log_from=x")
                .unwrap()
                .as_str(),
            "https://www.toutiao.com/article/7714217577257386559/"
        );
    }

    #[test]
    fn rejects_unsupported_paths() {
        for raw in [
            "https://www.toutiao.com/c/user/123",
            "https://www.toutiao.com/article/",
            "https://www.toutiao.com/article/abc",
            "https://www.toutiao.com/is/",
        ] {
            let url = Url::parse(raw).unwrap();
            assert!(normalize_share_url(&url).is_err(), "{raw}");
        }
    }
}
