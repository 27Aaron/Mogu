//! Extract and normalize Weibo post URLs.

use std::sync::OnceLock;

use regex::Regex;
use url::Url;

use crate::{
    Error, Result,
    platforms::util::{has_identifier_suffix, is_embedded_match, with_default_scheme},
    url::trim_url_candidate,
};

const STATUS_HOST: &str = "weibo.com";
const STATUS_HOST_WWW: &str = "www.weibo.com";
const MOBILE_HOST: &str = "m.weibo.cn";
const VIDEO_HOST: &str = "video.weibo.com";
const MAPP_HOST: &str = "mapp.api.weibo.cn";
const MAX_ID_LEN: usize = 20;
const MIN_ID_LEN: usize = 6;
const MAX_OID_LEN: usize = 64;

pub(super) enum ShareTarget {
    Status { id: String, canonical_url: Url },
    Tv { oid: String, canonical_url: Url },
    Short { url: Url },
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    static URL_PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = URL_PATTERN.get_or_init(|| {
        Regex::new(concat!(
            r#"(?i)(?:https?://)?"#,
            r#"(?:"#,
            r#"(?:www\.)?weibo\.com/tv/show/[A-Za-z0-9:_-]{3,64}"#,
            r#"|(?:www\.)?weibo\.com/detail/[A-Za-z0-9]{6,20}"#,
            r#"|(?:www\.)?weibo\.com/\d{1,20}/[A-Za-z0-9]{6,20}"#,
            r#"|m\.weibo\.cn/(?:status|detail)/[A-Za-z0-9]{6,20}"#,
            r#"|video\.weibo\.com/show\?[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
            r#"|mapp\.api\.weibo\.cn/fx/[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
            r#")"#,
        ))
        .expect("constant Weibo URL regex must compile")
    });

    for matched in pattern.find_iter(input) {
        // The id patterns are length-capped, so without the suffix guard an
        // over-long id would be silently truncated to another post's id.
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
                ShareTarget::Status { canonical_url, .. } => canonical_url,
                ShareTarget::Tv { canonical_url, .. } => canonical_url,
                ShareTarget::Short { url } => url,
            });
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn normalize_share_url(url: &Url) -> Result<ShareTarget> {
    let url = normalize_https_url(url)?;
    let host = url.host_str().ok_or(Error::UnsupportedUrl)?;
    if host.eq_ignore_ascii_case(STATUS_HOST) || host.eq_ignore_ascii_case(STATUS_HOST_WWW) {
        return status_target(&url);
    }
    if host.eq_ignore_ascii_case(MOBILE_HOST) {
        return mobile_target(&url);
    }
    if host.eq_ignore_ascii_case(VIDEO_HOST) {
        return video_show_target(&url);
    }
    if host.eq_ignore_ascii_case(MAPP_HOST) {
        return mapp_target(&url);
    }
    Err(Error::UnsupportedUrl)
}

fn status_target(url: &Url) -> Result<ShareTarget> {
    let segments = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    let id = match segments.as_slice() {
        ["detail", id] => *id,
        [uid, id] if uid.bytes().all(|byte| byte.is_ascii_digit()) => *id,
        ["tv", "show", oid] => return tv_target(oid),
        _ => return Err(Error::UnsupportedUrl),
    };
    status_id_target(id)
}

fn mobile_target(url: &Url) -> Result<ShareTarget> {
    let segments = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    let id = match segments.as_slice() {
        ["status", id] | ["detail", id] => *id,
        _ => return Err(Error::UnsupportedUrl),
    };
    status_id_target(id)
}

fn video_show_target(url: &Url) -> Result<ShareTarget> {
    if url.path() != "/show" {
        return Err(Error::UnsupportedUrl);
    }
    let mut fid = None;
    for (key, value) in url.query_pairs() {
        if key != "fid" {
            continue;
        }
        if fid.is_some() {
            return Err(Error::UnsupportedUrl);
        }
        fid = Some(value);
    }
    let fid = fid.ok_or(Error::UnsupportedUrl)?;
    tv_target(&fid)
}

fn mapp_target(url: &Url) -> Result<ShareTarget> {
    let path = url.path();
    let Some(rest) = path.strip_prefix("/fx/") else {
        return Err(Error::UnsupportedUrl);
    };
    if rest.is_empty() {
        return Err(Error::UnsupportedUrl);
    }
    let mut short = url.clone();
    short.set_query(None);
    short.set_fragment(None);
    Ok(ShareTarget::Short { url: short })
}

fn status_id_target(raw_id: &str) -> Result<ShareTarget> {
    if !valid_identifier(raw_id) {
        return Err(Error::UnsupportedUrl);
    }
    let canonical_url = Url::parse(&format!("https://{STATUS_HOST}/detail/{raw_id}"))
        .expect("validated Weibo id always creates a URL");
    Ok(ShareTarget::Status {
        id: raw_id.to_owned(),
        canonical_url,
    })
}

fn tv_target(raw_oid: &str) -> Result<ShareTarget> {
    if raw_oid.is_empty()
        || raw_oid.len() > MAX_OID_LEN
        || !raw_oid
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-'))
    {
        return Err(Error::UnsupportedUrl);
    }
    let canonical_url = Url::parse(&format!("https://{STATUS_HOST}/tv/show/{raw_oid}"))
        .expect("validated Weibo oid always creates a URL");
    Ok(ShareTarget::Tv {
        oid: raw_oid.to_owned(),
        canonical_url,
    })
}

fn valid_identifier(value: &str) -> bool {
    (MIN_ID_LEN..=MAX_ID_LEN).contains(&value.len())
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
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
        || ![
            STATUS_HOST,
            STATUS_HOST_WWW,
            MOBILE_HOST,
            VIDEO_HOST,
            MAPP_HOST,
        ]
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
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

/// True when `url` is an HTTPS Weibo page on a reviewed host.
pub(super) fn is_page_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            !host.ends_with('.')
                && [
                    STATUS_HOST,
                    STATUS_HOST_WWW,
                    MOBILE_HOST,
                    VIDEO_HOST,
                    MAPP_HOST,
                ]
                .iter()
                .any(|allowed| host.eq_ignore_ascii_case(allowed))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_hosts_do_not_extract_as_weibo() {
        assert!(matches!(
            extract_share_url("https://evilweibo.com/detail/4588187286771006"),
            Err(Error::UnsupportedUrl)
        ));
        assert!(matches!(
            extract_share_url("https://weibo.com.evil.test/detail/4588187286771006"),
            Err(Error::UnsupportedUrl)
        ));
    }

    #[test]
    fn rejects_identifiers_glued_to_extra_characters() {
        // The patterns cap ids at 20 characters; without the suffix guard each
        // of these would resolve as a truncated, different post id.
        for raw in [
            "https://weibo.com/detail/4588187286771006abcde",
            "https://m.weibo.cn/status/4588187286771006abcde",
            "https://weibo.com/1234567890/NexampleExtraLong0123",
            "https://weibo.com/1234567890/Nexample_1",
        ] {
            assert!(
                matches!(extract_share_url(raw), Err(Error::UnsupportedUrl)),
                "expected rejection for {raw}"
            );
        }
        // A query, fragment, or path separator after the id stays supported.
        assert_eq!(
            extract_share_url("https://weibo.com/1234567890/Nexample?from=page")
                .unwrap()
                .as_str(),
            "https://weibo.com/detail/Nexample"
        );
    }

    #[test]
    fn accepts_schemeless_detail_links() {
        assert_eq!(
            extract_share_url("看看 weibo.com/detail/4588187286771006。")
                .unwrap()
                .as_str(),
            "https://weibo.com/detail/4588187286771006"
        );
    }

    #[test]
    fn rejects_unsupported_paths() {
        for raw in [
            "https://weibo.com/u/1234567890",
            "https://weibo.com/ttarticle/p/show?id=2309405312350592041114",
            "https://weibo.com/tv/show/",
            "https://video.weibo.com/show",
            "https://mapp.api.weibo.cn/",
        ] {
            let url = Url::parse(raw).unwrap();
            assert!(normalize_share_url(&url).is_err(), "{raw}");
        }
    }
}
