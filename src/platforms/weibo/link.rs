use url::Url;

use crate::{
    error::{Error, Result},
    url::extract_url_candidates,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeiboRef {
    Status { id: String, url: Url },
    Tv { oid: String, url: Url },
    Short { url: Url },
}

impl WeiboRef {
    pub fn into_url(self) -> Url {
        match self {
            Self::Status { url, .. } | Self::Tv { url, .. } | Self::Short { url } => url,
        }
    }
}

/// Extract the first valid Weibo URL from a share text or URL.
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

pub fn normalize(url: &Url) -> Result<WeiboRef> {
    let url = normalize_https(url)?;
    let host = url
        .host_str()
        .ok_or_else(|| Error::UnsupportedUrl(url.to_string()))?
        .to_ascii_lowercase();

    match host.as_str() {
        "weibo.com" | "www.weibo.com" | "weibo.cn" | "www.weibo.cn" => desktop_target(&url),
        "m.weibo.cn" => mobile_target(&url),
        "video.weibo.com" => video_show_target(&url),
        "mapp.api.weibo.cn" => mapp_target(&url),
        _ => Err(unsupported(&url)),
    }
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

fn desktop_target(url: &Url) -> Result<WeiboRef> {
    let segments = path_segments(url);
    match segments.as_slice() {
        ["detail", id] | ["status", id] => status_target(id, url),
        ["tv", "show", oid] => tv_target(oid, url),
        [uid, id] if !uid.is_empty() && uid.bytes().all(|byte| byte.is_ascii_digit()) => {
            status_target(id, url)
        }
        _ => Err(unsupported(url)),
    }
}

fn mobile_target(url: &Url) -> Result<WeiboRef> {
    let segments = path_segments(url);
    match segments.as_slice() {
        ["status", id] | ["detail", id] | ["statuses", id] => status_target(id, url),
        _ => Err(unsupported(url)),
    }
}

fn video_show_target(url: &Url) -> Result<WeiboRef> {
    if url.path() != "/show" {
        return Err(unsupported(url));
    }
    let mut fid = None;
    for (key, value) in url.query_pairs() {
        if key != "fid" {
            continue;
        }
        if fid.is_some() || value.is_empty() {
            return Err(unsupported(url));
        }
        fid = Some(value.into_owned());
    }
    let fid = fid.ok_or_else(|| unsupported(url))?;
    tv_target(&fid, url)
}

fn mapp_target(url: &Url) -> Result<WeiboRef> {
    let Some(rest) = url.path().strip_prefix("/fx/") else {
        return Err(unsupported(url));
    };
    if rest.is_empty() {
        return Err(unsupported(url));
    }
    let mut short = url.clone();
    short.set_query(None);
    short.set_fragment(None);
    Ok(WeiboRef::Short { url: short })
}

fn status_target(id: &str, original: &Url) -> Result<WeiboRef> {
    if !valid_status_id(id) {
        return Err(unsupported(original));
    }
    let url = Url::parse(&format!("https://weibo.com/detail/{id}"))
        .expect("validated status id must build a URL");
    Ok(WeiboRef::Status {
        id: id.to_owned(),
        url,
    })
}

fn tv_target(oid: &str, original: &Url) -> Result<WeiboRef> {
    if !valid_oid(oid) {
        return Err(unsupported(original));
    }
    let url = Url::parse(&format!("https://weibo.com/tv/show/{oid}"))
        .expect("validated tv oid must build a URL");
    Ok(WeiboRef::Tv {
        oid: oid.to_owned(),
        url,
    })
}

fn valid_status_id(id: &str) -> bool {
    (6..=32).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn valid_oid(oid: &str) -> bool {
    (3..=64).contains(&oid.len())
        && oid
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-'))
}

fn path_segments(url: &Url) -> Vec<&str> {
    url.path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

fn unsupported(url: &Url) -> Error {
    Error::UnsupportedUrl(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_share_text_variants() {
        assert_eq!(
            extract("看看这个 https://weibo.com/2247657845/RxXcJu4Fb 。")
                .unwrap()
                .as_str(),
            "https://weibo.com/detail/RxXcJu4Fb"
        );
        assert_eq!(
            extract("https://m.weibo.cn/status/5380924097167769")
                .unwrap()
                .as_str(),
            "https://weibo.com/detail/5380924097167769"
        );
        assert_eq!(
            extract("https://weibo.com/tv/show/1034:5380919452958736")
                .unwrap()
                .as_str(),
            "https://weibo.com/tv/show/1034:5380919452958736"
        );
        assert_eq!(
            extract("https://video.weibo.com/show?fid=1034:5380919452958736&foo=bar")
                .unwrap()
                .as_str(),
            "https://weibo.com/tv/show/1034:5380919452958736"
        );
    }

    #[test]
    fn strips_tracking_parameters() {
        assert_eq!(
            extract("https://weibo.com/2247657845/RxXcJu4Fb?from=page_100505&wvr=6&mod=weibotime")
                .unwrap()
                .as_str(),
            "https://weibo.com/detail/RxXcJu4Fb"
        );
        assert_eq!(
            extract("https://m.weibo.cn/status/RxXcJu4Fb?jumpfrom=weibocom&from=10C4193010")
                .unwrap()
                .as_str(),
            "https://weibo.com/detail/RxXcJu4Fb"
        );
    }

    #[test]
    fn rejects_unrelated_or_embedded_hosts() {
        for input in [
            "https://evilweibo.com/detail/5380924097167769",
            "https://weibo.com.evil.test/detail/5380924097167769",
            "https://weibo.com/u/1234567890",
            "https://weibo.com/ttarticle/p/show?id=2309405312350592041114",
            "https://example.com/detail/5380924097167769",
        ] {
            assert!(extract(input).is_err(), "{input}");
        }
    }

    #[test]
    fn short_link_is_preserved_without_query() {
        let url = extract("https://mapp.api.weibo.cn/fx/abc123?from=1").unwrap();
        assert_eq!(url.as_str(), "https://mapp.api.weibo.cn/fx/abc123");
    }

    #[test]
    fn upgrades_http_to_https() {
        let url = extract("http://weibo.com/detail/RxXcJu4Fb").unwrap();
        assert_eq!(url.scheme(), "https");
    }
}
