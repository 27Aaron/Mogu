use reqwest::{
    Client, RequestBuilder, Response, StatusCode,
    header::{ACCEPT, ACCEPT_LANGUAGE, COOKIE, LOCATION, REFERER, USER_AGENT},
};
use url::Url;

use crate::{
    cookie::normalize_cookie,
    error::{Error, Result},
};

use super::link::{self, DouyinKind, DouyinRef};

const MOBILE_USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 \
    (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";
const SHARE_REFERER: &str = "https://www.iesdouyin.com/";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

/// Follow a `v.douyin.com` short link until it reaches a canonical video or
/// note URL on an allowed Douyin host.
pub async fn resolve_target(
    client: &Client,
    target: DouyinRef,
    cookie: Option<String>,
) -> Result<DouyinRef> {
    match target {
        DouyinRef::Short { url } => {
            let final_url = follow_short(client, url, cookie).await?;
            match link::normalize(&final_url) {
                Ok(inner @ DouyinRef::Aweme { .. }) => Ok(inner),
                _ => Err(Error::NotFound),
            }
        }
        other => Ok(other),
    }
}

async fn follow_short(client: &Client, start: Url, cookie: Option<String>) -> Result<Url> {
    let mut current = start;
    for _ in 0..=MAX_REDIRECTS {
        let response = build_share_request(client, current.clone(), &cookie)
            .send()
            .await
            .map_err(map_network_error)?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or(Error::UpstreamChanged)?;
            let mut next = current.join(location).map_err(|_| Error::UpstreamChanged)?;
            let host = next.host_str().ok_or(Error::UpstreamChanged)?;
            if !link::is_allowed_page_host(host) {
                return Err(Error::UpstreamChanged);
            }
            next.set_fragment(None);
            current = next;
            continue;
        }
        map_status(response.status())?;
        return Ok(current);
    }
    Err(Error::UpstreamChanged)
}

/// Fetch the mobile share page HTML that carries `window._ROUTER_DATA`.
pub async fn fetch_share_page(
    client: &Client,
    target: &DouyinRef,
    cookie: Option<String>,
) -> Result<String> {
    let (id, kind) = match target {
        DouyinRef::Aweme { id, kind, .. } => (id, *kind),
        DouyinRef::Short { .. } => return Err(Error::UpstreamChanged),
    };
    let section = match kind {
        DouyinKind::Note => "note",
        DouyinKind::Video | DouyinKind::Unknown => "video",
    };
    let mut url = Url::parse(&format!("https://www.iesdouyin.com/share/{section}/{id}/"))
        .map_err(|_| Error::UpstreamChanged)?;

    for _ in 0..=2 {
        let response = build_share_request(client, url.clone(), &cookie)
            .send()
            .await
            .map_err(map_network_error)?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or(Error::UpstreamChanged)?;
            let next = url.join(location).map_err(|_| Error::UpstreamChanged)?;
            let host = next.host_str().ok_or(Error::UpstreamChanged)?;
            if !link::is_allowed_page_host(host) {
                return Err(Error::UpstreamChanged);
            }
            url = next;
            continue;
        }
        map_status(response.status())?;
        let bytes = read_limited(response, MAX_RESPONSE_BYTES).await?;
        return String::from_utf8(bytes).map_err(|_| Error::UpstreamChanged);
    }
    Err(Error::UpstreamChanged)
}

fn build_share_request(client: &Client, url: Url, cookie: &Option<String>) -> RequestBuilder {
    let mut request = client
        .get(url)
        .header(
            ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
        .header(REFERER, SHARE_REFERER)
        .header(USER_AGENT, MOBILE_USER_AGENT);
    if let Some(cookie) = cookie
        .as_deref()
        .map(normalize_cookie)
        .filter(|value| !value.is_empty())
    {
        request = request.header(COOKIE, cookie);
    }
    request
}

async fn read_limited(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(map_network_error)? {
        if bytes.len() + chunk.len() > limit {
            return Err(Error::UpstreamChanged);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn map_status(status: StatusCode) -> Result<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        status if status.as_u16() == 418 => Err(Error::RateLimited),
        status if status.is_redirection() => Err(Error::UpstreamChanged),
        status => Err(Error::Network(format!("上游返回 HTTP {}", status.as_u16()))),
    }
}

fn map_network_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error::Network("请求超时".into())
    } else {
        Error::Network(error.without_url().to_string())
    }
}
