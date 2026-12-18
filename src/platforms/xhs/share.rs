//! Extract and normalize Xiaohongshu / RedNote share URLs and note identifiers.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:[a-z0-9-]+\.)?(?:xiaohongshu|xhslink|rednote)\.(?:com|cn)/[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant XHS regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if !is_allowed_xhs_host(&url) {
            continue;
        }
        if is_short_link(&url) || extract_note_id(&url).is_some() {
            url.set_fragment(None);
            return Ok(url);
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn is_allowed_xhs_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            let h = host.to_ascii_lowercase();
            h == "xiaohongshu.com"
                || h.ends_with(".xiaohongshu.com")
                || h == "xhslink.com"
                || h.ends_with(".xhslink.com")
                || h == "rednote.com"
                || h.ends_with(".rednote.com")
        })
}

pub(super) fn is_short_link(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        let h = host.to_ascii_lowercase();
        h == "xhslink.com" || h.ends_with(".xhslink.com")
    })
}

pub(super) fn extract_note_id(url: &Url) -> Option<String> {
    static NOTE_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = NOTE_RE.get_or_init(|| {
        Regex::new(
            r"/(?:explore|discovery/item|user/profile/[A-Za-z0-9]+)/([A-Za-z0-9]{16,32})(?:/|$)",
        )
        .expect("constant XHS note ID regex")
    });
    regex
        .captures(url.path())
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned())
}

/// Strips `xsec_token` and `xsec_source` from the final canonical note URL.
pub(super) fn canonical_note_url(note_id: &str) -> Result<Url> {
    Url::parse(&format!("https://www.xiaohongshu.com/explore/{note_id}"))
        .map_err(|_| Error::UpstreamChanged)
}
