//! Extract and normalize Zuiyou share URLs.

use std::sync::OnceLock;

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

const SHARE_HOST: &str = "share.xiaochuankeji.cn";
const SHORT_HOST: &str = "s.izuiyou.com";
const SECONDARY_SHARE_HOST: &str = "share.izuiyou.com";
const MAX_PID_LEN: usize = 20;
const MAX_SHORT_CODE_LEN: usize = 64;

pub(super) enum ShareTarget {
    Post { pid: String, canonical_url: Url },
    Short { url: Url },
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    static URL_PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = URL_PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:https?://)?(?:share\.xiaochuankeji\.cn/hybrid/share/post\?[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*|s\.izuiyou\.com/s/[A-Za-z0-9_-]+/?)"#,
        )
        .expect("constant Zuiyou URL regex must compile")
    });

    for matched in pattern.find_iter(input) {
        if is_embedded_match(input, matched.start()) {
            continue;
        }
        let candidate = trim_url_candidate(matched.as_str());
        let candidate = with_default_scheme(candidate);
        let Ok(url) = Url::parse(&candidate) else {
            continue;
        };
        if let Ok(target) = normalize_share_url(&url) {
            return Ok(match target {
                ShareTarget::Post { canonical_url, .. } => canonical_url,
                ShareTarget::Short { url } => url,
            });
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn normalize_share_url(url: &Url) -> Result<ShareTarget> {
    let url = normalize_https_url(url)?;
    let host = url.host_str().ok_or(Error::UnsupportedUrl)?;
    if host.eq_ignore_ascii_case(SHARE_HOST) || host.eq_ignore_ascii_case(SECONDARY_SHARE_HOST) {
        return post_target(&url);
    }
    if host.eq_ignore_ascii_case(SHORT_HOST) {
        return short_target(&url);
    }
    Err(Error::UnsupportedUrl)
}

fn post_target(url: &Url) -> Result<ShareTarget> {
    if url.path() != "/hybrid/share/post" {
        return Err(Error::UnsupportedUrl);
    }
    let pid = pid_from_query(url)?.ok_or(Error::UnsupportedUrl)?;
    let canonical_url = Url::parse(&format!("https://{SHARE_HOST}/hybrid/share/post?pid={pid}"))
        .expect("validated Zuiyou pid always creates a URL");
    Ok(ShareTarget::Post { pid, canonical_url })
}

fn short_target(url: &Url) -> Result<ShareTarget> {
    let segments = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    let code = match segments.as_slice() {
        ["s", code] => *code,
        _ => return Err(Error::UnsupportedUrl),
    };
    if code.is_empty()
        || code.len() > MAX_SHORT_CODE_LEN
        || !code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(Error::UnsupportedUrl);
    }
    let url = Url::parse(&format!("https://{SHORT_HOST}/s/{code}"))
        .expect("validated Zuiyou short code always creates a URL");
    Ok(ShareTarget::Short { url })
}

fn pid_from_query(url: &Url) -> Result<Option<String>> {
    let mut pid = None;
    for (key, value) in url.query_pairs() {
        if key != "pid" {
            continue;
        }
        if pid.is_some() {
            return Err(Error::UnsupportedUrl);
        }
        let value = value.trim();
        if value.is_empty()
            || value.len() > MAX_PID_LEN
            || !value.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(Error::UnsupportedUrl);
        }
        let numeric = value.parse::<u64>().map_err(|_| Error::UnsupportedUrl)?;
        pid = Some(numeric.to_string());
    }
    Ok(pid)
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
        || !(host.eq_ignore_ascii_case(SHARE_HOST)
            || host.eq_ignore_ascii_case(SHORT_HOST)
            || host.eq_ignore_ascii_case(SECONDARY_SHARE_HOST))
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

/// True when `url` is an HTTPS Zuiyou share or short-link page.
pub(super) fn is_page_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            !host.ends_with('.')
                && [SHARE_HOST, SHORT_HOST, SECONDARY_SHARE_HOST]
                    .iter()
                    .any(|allowed| host.eq_ignore_ascii_case(allowed))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_hosts_do_not_extract_as_zuiyou() {
        assert!(matches!(
            extract_share_url("https://evilshare.xiaochuankeji.cn/hybrid/share/post?pid=1"),
            Err(Error::UnsupportedUrl)
        ));
        assert!(matches!(
            extract_share_url("https://s.izuiyou.com.evil.test/s/abc"),
            Err(Error::UnsupportedUrl)
        ));
    }

    #[test]
    fn accepts_schemeless_share_links() {
        assert_eq!(
            extract_share_url("看看 share.xiaochuankeji.cn/hybrid/share/post?pid=423835942。")
                .unwrap()
                .as_str(),
            "https://share.xiaochuankeji.cn/hybrid/share/post?pid=423835942"
        );
    }

    #[test]
    fn rejects_duplicate_pids() {
        let url =
            Url::parse("https://share.xiaochuankeji.cn/hybrid/share/post?pid=1&pid=2").unwrap();
        assert!(normalize_share_url(&url).is_err());
    }

    #[test]
    fn page_host_set_is_explicit() {
        assert!(is_page_host(
            &Url::parse("https://share.izuiyou.com/hybrid/share/post?pid=1").unwrap()
        ));
        assert!(!is_page_host(
            &Url::parse("https://www.izuiyou.com/hybrid/share/post?pid=1").unwrap()
        ));
    }
}
