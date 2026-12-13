//! Extract and normalize Weixin share URLs, then derive media URLs.

use regex::Regex;
use url::Url;

use crate::{Error, Result, media::host::is_reviewed_https_url, url::trim_url_candidate};

use super::hosts::REVIEWED_MEDIA_HOSTS;

const SHARE_HOST: &str = "weixin.qq.com";
const PREVIEW_HOST: &str = "channels.weixin.qq.com";
const PREVIEW_PATH: &str = "/finder-preview/pages/sph";

pub(super) struct NormalizedShareUrl {
    pub(super) share_id: String,
    pub(super) canonical_url: Url,
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    static URL_PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let pattern = URL_PATTERN.get_or_init(|| {
        // Like the other adapters, the scheme is case-insensitive and the
        // candidate stops at the first character that cannot belong to a URL,
        // so text glued to the link never becomes part of the share id. The
        // apostrophe is left out too: it never appears in these links, and a
        // closing quote must not be glued onto the share id.
        Regex::new(concat!(
            r#"(?i)https?://(?:weixin\.qq\.com/sph/"#,
            r#"|channels\.weixin\.qq\.com/finder-preview/pages/sph\?)"#,
            r#"[A-Za-z0-9._~:/?#@!$&()*+,;=%-]*"#,
        ))
        .expect("constant URL regex must compile")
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
    // `http` is accepted and upgraded below; the canonical URL is always
    // rebuilt on HTTPS, so nothing is ever downgraded.
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        // Only the default HTTPS port is accepted, written explicitly or not.
        || url.port().is_some_and(|port| port != 443)
        || url.fragment().is_some()
    {
        return Err(Error::UnsupportedUrl);
    }

    let host = url.host_str().ok_or(Error::UnsupportedUrl)?;
    if host.ends_with('.') {
        return Err(Error::UnsupportedUrl);
    }
    let host = host.to_ascii_lowercase();

    let share_id = match host.as_str() {
        SHARE_HOST => {
            if url.query().is_some() {
                return Err(Error::UnsupportedUrl);
            }
            url.path()
                .strip_prefix("/sph/")
                .filter(|value| !value.is_empty() && !value.contains('/'))
                .ok_or(Error::UnsupportedUrl)?
                .to_owned()
        }
        PREVIEW_HOST => {
            if url.path() != PREVIEW_PATH {
                return Err(Error::UnsupportedUrl);
            }
            query_value(url, "id").ok_or(Error::UnsupportedUrl)?
        }
        _ => return Err(Error::UnsupportedUrl),
    };

    if !(6..=128).contains(&share_id.len())
        || !share_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(Error::UnsupportedUrl);
    }

    let canonical_url = Url::parse(&format!("https://weixin.qq.com/sph/{share_id}"))
        .expect("validated share id always creates a URL");
    Ok(NormalizedShareUrl {
        share_id,
        canonical_url,
    })
}

pub fn derive_direct_media_url(source: &Url) -> Option<Url> {
    if !is_allowed_media_url(source) {
        return None;
    }

    let file_key = query_value(source, "encfilekey")?;
    let token = query_value(source, "token")?;
    let mut direct = source.clone();
    direct.set_query(None);
    direct.set_fragment(None);
    direct
        .query_pairs_mut()
        .append_pair("encfilekey", &file_key)
        .append_pair("token", &token);

    Some(direct)
}

pub(super) fn is_allowed_media_url(url: &Url) -> bool {
    is_reviewed_https_url(url, REVIEWED_MEDIA_HOSTS)
}

pub(super) fn query_value(url: &Url, name: &str) -> Option<String> {
    let mut values = url
        .query_pairs()
        .filter(|(key, value)| key == name && !value.is_empty())
        .map(|(_, value)| value);
    let first = values.next()?;
    values
        .all(|value| value.as_ref() == first.as_ref())
        .then(|| first.into_owned())
}
