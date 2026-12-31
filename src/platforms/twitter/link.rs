use url::Url;

use crate::{
    error::{Error, Result},
    url::extract_url_candidates,
};

const ALLOWED_HOSTS: &[&str] = &[
    "x.com",
    "www.x.com",
    "mobile.x.com",
    "m.x.com",
    "twitter.com",
    "www.twitter.com",
    "mobile.twitter.com",
    "m.twitter.com",
    "fixupx.com",
    "www.fixupx.com",
    "fxtwitter.com",
    "www.fxtwitter.com",
    "vxtwitter.com",
    "www.vxtwitter.com",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TweetTarget {
    pub id: String,
    pub url: Url,
}

/// Extract the first valid X/Twitter status URL from share text or a URL.
pub fn extract(input: &str) -> Result<Url> {
    for candidate in extract_url_candidates(input) {
        let Ok(url) = Url::parse(&candidate) else {
            continue;
        };
        if let Ok(target) = normalize(&url) {
            return Ok(target.url);
        }
    }
    let preview: String = input.trim().chars().take(60).collect();
    Err(Error::UnsupportedUrl(preview))
}

pub fn normalize(url: &Url) -> Result<TweetTarget> {
    let url = normalize_https(url)?;
    let host = url
        .host_str()
        .ok_or_else(|| Error::UnsupportedUrl(url.to_string()))?
        .to_ascii_lowercase();
    if !ALLOWED_HOSTS.iter().any(|allowed| host == *allowed) {
        return Err(unsupported(&url));
    }

    let segments: Vec<&str> = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let Some(status_index) = segments
        .iter()
        .position(|segment| segment.eq_ignore_ascii_case("status"))
    else {
        return Err(unsupported(&url));
    };
    let Some(id) = segments.get(status_index + 1).copied() else {
        return Err(unsupported(&url));
    };
    if !valid_id(id) {
        return Err(unsupported(&url));
    }

    let user = if status_index == 1
        && !segments[0].eq_ignore_ascii_case("i")
        && valid_username(segments[0])
    {
        Some(segments[0])
    } else {
        None
    };
    let canonical = match user {
        Some(user) => format!("https://x.com/{user}/status/{id}"),
        None => format!("https://x.com/i/status/{id}"),
    };
    let url = Url::parse(&canonical).map_err(|_| unsupported(&url))?;
    Ok(TweetTarget {
        id: id.to_owned(),
        url,
    })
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
    (1..=32).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit())
}

fn valid_username(username: &str) -> bool {
    (1..=15).contains(&username.len())
        && username
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn unsupported(url: &Url) -> Error {
    Error::UnsupportedUrl(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_supported_x_url_forms() {
        for input in [
            "https://x.com/NASA/status/2138009661886365950",
            "https://twitter.com/NASA/status/2138009661886365950",
            "https://mobile.twitter.com/NASA/status/2138009661886365950",
            "https://fixupx.com/NASA/status/2138009661886365950",
            "https://fxtwitter.com/NASA/status/2138009661886365950",
            "https://vxtwitter.com/NASA/status/2138009661886365950",
            "https://x.com/NASA/status/2138009661886365950/photo/1",
            "https://x.com/NASA/status/2138009661886365950?s=20&t=tracking",
        ] {
            assert_eq!(
                extract(input).unwrap().as_str(),
                "https://x.com/NASA/status/2138009661886365950",
                "{input}"
            );
        }
        assert_eq!(
            extract("https://x.com/i/status/2138009661886365950")
                .unwrap()
                .as_str(),
            "https://x.com/i/status/2138009661886365950"
        );
        assert_eq!(
            extract("https://x.com/i/web/status/2138009661886365950")
                .unwrap()
                .as_str(),
            "https://x.com/i/status/2138009661886365950"
        );
    }

    #[test]
    fn extracts_from_share_text() {
        assert_eq!(
            extract("看看这个 https://x.com/NASA/status/2137866262650687852。")
                .unwrap()
                .as_str(),
            "https://x.com/NASA/status/2137866262650687852"
        );
    }

    #[test]
    fn rejects_unrelated_hosts_and_paths() {
        for input in [
            "https://evilx.com/NASA/status/2138009661886365950",
            "https://x.com.evil.test/NASA/status/2138009661886365950",
            "https://example.com/NASA/status/2138009661886365950",
            "https://x.com/NASA",
            "https://x.com/NASA/status/not-a-number",
            "https://x.com/i/article/1234567890",
        ] {
            assert!(extract(input).is_err(), "{input}");
        }
    }

    #[test]
    fn upgrades_http_to_https() {
        let url = extract("http://twitter.com/NASA/status/2138009661886365950").unwrap();
        assert_eq!(
            url.as_str(),
            "https://x.com/NASA/status/2138009661886365950"
        );
    }
}
