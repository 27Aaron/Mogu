use url::Url;

use crate::{
    error::{Error, Result},
    url::extract_url_candidates,
};

const ALLOWED_HOSTS: &[&str] = &[
    "douyin.com",
    "www.douyin.com",
    "m.douyin.com",
    "iesdouyin.com",
    "www.iesdouyin.com",
    "v.douyin.com",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DouyinKind {
    Video,
    Note,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DouyinRef {
    Aweme {
        id: String,
        kind: DouyinKind,
        url: Url,
    },
    Short {
        url: Url,
    },
}

impl DouyinRef {
    pub fn into_url(self) -> Url {
        match self {
            Self::Aweme { url, .. } | Self::Short { url } => url,
        }
    }
}

/// Extract the first valid Douyin URL from share text or a URL.
pub fn extract(input: &str) -> Result<Url> {
    for candidate in extract_url_candidates(input) {
        let Ok(url) = Url::parse(&candidate) else {
            continue;
        };
        if let Ok(target) = normalize(&url) {
            return Ok(target.into_url());
        }
    }
    let preview: String = input.trim().chars().take(60).collect();
    Err(Error::UnsupportedUrl(preview))
}

pub fn normalize(url: &Url) -> Result<DouyinRef> {
    let url = normalize_https(url)?;
    let host = url
        .host_str()
        .ok_or_else(|| Error::UnsupportedUrl(url.to_string()))?
        .to_ascii_lowercase();
    if !ALLOWED_HOSTS.contains(&host.as_str()) {
        return Err(unsupported(&url));
    }

    if host == "v.douyin.com" {
        let code = url
            .path()
            .split('/')
            .find(|segment| !segment.is_empty())
            .ok_or_else(|| unsupported(&url))?;
        if !valid_short_code(code) {
            return Err(unsupported(&url));
        }
        let short =
            Url::parse(&format!("https://v.douyin.com/{code}/")).map_err(|_| unsupported(&url))?;
        return Ok(DouyinRef::Short { url: short });
    }

    let path = url.path();
    if path.starts_with("/share/user") || path.starts_with("/qishui") {
        return Err(unsupported(&url));
    }

    if let Some(id) = query_id(&url, "modal_id").or_else(|| query_id(&url, "vid")) {
        return aweme_target(&id, DouyinKind::Unknown, &url);
    }

    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let (kind, id) = match segments.as_slice() {
        ["video", id] | ["shipin", id] => (DouyinKind::Video, *id),
        ["note", id] => (DouyinKind::Note, *id),
        ["share", "video", id] => (DouyinKind::Video, *id),
        ["share", "note", id] => (DouyinKind::Note, *id),
        _ => return Err(unsupported(&url)),
    };
    aweme_target(id, kind, &url)
}

fn aweme_target(id: &str, kind: DouyinKind, original: &Url) -> Result<DouyinRef> {
    if !valid_id(id) {
        return Err(unsupported(original));
    }
    let path = match kind {
        DouyinKind::Note => "note",
        DouyinKind::Video | DouyinKind::Unknown => "video",
    };
    let url = Url::parse(&format!("https://www.douyin.com/{path}/{id}"))
        .map_err(|_| unsupported(original))?;
    Ok(DouyinRef::Aweme {
        id: id.to_owned(),
        kind,
        url,
    })
}

fn query_id(url: &Url, name: &str) -> Option<String> {
    let mut found = None;
    for (key, value) in url.query_pairs() {
        if key == name && valid_id(&value) {
            if found.is_some() {
                return None;
            }
            found = Some(value.into_owned());
        }
    }
    found
}

fn normalize_https(url: &Url) -> Result<Url> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(unsupported(url));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(unsupported(url));
    }
    if url.port().is_some_and(|port| port != 443) {
        return Err(unsupported(url));
    }
    let host = url.host_str().ok_or_else(|| unsupported(url))?;
    if host.is_empty() || host.ends_with('.') {
        return Err(unsupported(url));
    }
    let mut normalized = url.clone();
    if normalized.scheme() != "https" {
        normalized
            .set_scheme("https")
            .map_err(|_| unsupported(url))?;
    }
    normalized.set_fragment(None);
    Ok(normalized)
}

fn valid_id(id: &str) -> bool {
    (10..=25).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit())
}

fn valid_short_code(code: &str) -> bool {
    (1..=64).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn unsupported(url: &Url) -> Error {
    Error::UnsupportedUrl(url.to_string())
}

/// Whether a redirected page URL stays on a reviewed Douyin host.
pub fn is_allowed_page_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    ALLOWED_HOSTS.contains(&host.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalized(input: &str) -> String {
        let url = Url::parse(input).unwrap();
        normalize(&url).unwrap().into_url().to_string()
    }

    #[test]
    fn normalizes_supported_urls() {
        assert_eq!(
            normalized("https://www.douyin.com/video/7615533976798727464"),
            "https://www.douyin.com/video/7615533976798727464"
        );
        assert_eq!(
            normalized("https://www.douyin.com/note/7573703172079212729"),
            "https://www.douyin.com/note/7573703172079212729"
        );
        assert_eq!(
            normalized("https://www.iesdouyin.com/share/video/7615533976798727464/"),
            "https://www.douyin.com/video/7615533976798727464"
        );
        assert_eq!(
            normalized("https://www.iesdouyin.com/share/note/7573703172079212729/"),
            "https://www.douyin.com/note/7573703172079212729"
        );
        assert_eq!(
            normalized("https://www.douyin.com/discover?modal_id=7615533976798727464"),
            "https://www.douyin.com/video/7615533976798727464"
        );
        assert_eq!(
            normalized("https://www.douyin.com/user/abc?modal_id=7615533976798727464&from=x"),
            "https://www.douyin.com/video/7615533976798727464"
        );
        assert_eq!(
            normalized("https://v.douyin.com/iABC123/"),
            "https://v.douyin.com/iABC123/"
        );
    }

    #[test]
    fn extracts_from_share_text() {
        assert_eq!(
            extract("看看这个 https://www.douyin.com/video/7615533976798727464，不错")
                .unwrap()
                .as_str(),
            "https://www.douyin.com/video/7615533976798727464"
        );
        assert_eq!(
            extract("口令 https://v.douyin.com/iABC123/ 复制打开")
                .unwrap()
                .as_str(),
            "https://v.douyin.com/iABC123/"
        );
    }

    #[test]
    fn rejects_unrelated_urls() {
        for input in [
            "https://evil-douyin.com/video/7615533976798727464",
            "https://www.douyin.com.evil.test/video/7615533976798727464",
            "https://www.douyin.com/share/user/MS4wLjABAAAA",
            "https://www.douyin.com/qishui/share/video/7615533976798727464",
            "https://www.douyin.com/user/abc",
            "https://www.douyin.com/video/not-a-number",
            "https://v.douyin.com/",
        ] {
            assert!(extract(input).is_err(), "{input}");
        }
    }

    #[test]
    fn upgrades_http_to_https() {
        assert_eq!(
            extract("http://www.douyin.com/video/7615533976798727464")
                .unwrap()
                .as_str(),
            "https://www.douyin.com/video/7615533976798727464"
        );
    }
}
