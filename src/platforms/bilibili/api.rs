use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::{
    Client, RequestBuilder, Response, StatusCode,
    header::{ACCEPT, COOKIE, LOCATION, REFERER},
};
use serde_json::Value;
use url::Url;

use crate::{
    cookie::normalize_cookie,
    error::{Error, Result},
};

use super::link::{self, BilibiliRef};

const API_HOST: &str = "https://api.bilibili.com";
const WEB_HOST: &str = "https://www.bilibili.com";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

pub async fn resolve_target(
    client: &Client,
    target: BilibiliRef,
    cookie: Option<String>,
) -> Result<BilibiliRef> {
    match target {
        BilibiliRef::Short { url } => {
            let final_url = follow_short(client, url, cookie).await?;
            match link::normalize(&final_url) {
                Ok(inner @ BilibiliRef::Video { .. })
                | Ok(inner @ BilibiliRef::Opus { .. })
                | Ok(inner @ BilibiliRef::Audio { .. }) => Ok(inner),
                Ok(BilibiliRef::Short { .. }) | Err(_) => Err(Error::NotFound),
            }
        }
        other => Ok(other),
    }
}

async fn follow_short(client: &Client, start: Url, cookie: Option<String>) -> Result<Url> {
    let mut current = start;
    for _ in 0..=MAX_REDIRECTS {
        let response = build_page_request(client, current.clone(), &cookie)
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

fn build_page_request(client: &Client, url: Url, cookie: &Option<String>) -> RequestBuilder {
    let mut request = client
        .get(url)
        .header(
            ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header(REFERER, "https://www.bilibili.com/");
    if let Some(cookie) = normalized_cookie(cookie) {
        request = request.header(COOKIE, cookie);
    }
    request
}

pub async fn fetch_buvid(client: &Client) -> Result<(String, String)> {
    let url = Url::parse(&format!("{API_HOST}/x/frontend/finger/spi"))
        .map_err(|_| Error::UpstreamChanged)?;
    let payload = api_get(client, url, None, "https://www.bilibili.com/").await?;
    let root: Value = serde_json::from_slice(&payload).map_err(|_| Error::UpstreamChanged)?;
    let data = root.get("data").ok_or(Error::UpstreamChanged)?;
    let b3 = data
        .get("b_3")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(Error::UpstreamChanged)?;
    let b4 = data
        .get("b_4")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(Error::UpstreamChanged)?;
    Ok((b3.to_owned(), b4.to_owned()))
}

pub async fn fetch_video_view(
    client: &Client,
    bvid: &str,
    cookie: Option<String>,
) -> Result<Vec<u8>> {
    let mut url = Url::parse(&format!("{API_HOST}/x/web-interface/view/detail"))
        .map_err(|_| Error::UpstreamChanged)?;
    url.query_pairs_mut().append_pair("bvid", bvid);
    api_get(client, url, cookie, "https://www.bilibili.com/").await
}

pub async fn fetch_playurl(
    client: &Client,
    bvid: &str,
    cid: u64,
    cookie: Option<String>,
    buvid: &(String, String),
    fnval: u32,
) -> Result<Vec<u8>> {
    let mut url =
        Url::parse(&format!("{API_HOST}/x/player/playurl")).map_err(|_| Error::UpstreamChanged)?;
    let cid_text = cid.to_string();
    let fnval_text = fnval.to_string();
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("bvid", bvid)
            .append_pair("cid", &cid_text)
            .append_pair("qn", "127")
            .append_pair("fnver", "0")
            .append_pair("fnval", &fnval_text)
            .append_pair("fourk", "1")
            .append_pair("gaia_source", "")
            .append_pair("from_client", "BROWSER")
            .append_pair("is_main_page", "false")
            .append_pair("need_fragment", "false")
            .append_pair("isGaiaAvoided", "true")
            .append_pair("web_location", "1315873")
            .append_pair("voice_balance", "1");
    }
    let cookie = merged_cookie(cookie, buvid);
    api_get(client, url, cookie, "https://www.bilibili.com/").await
}

pub async fn fetch_opus(
    client: &Client,
    id: &str,
    cookie: Option<String>,
    buvid: &(String, String),
) -> Result<Vec<u8>> {
    let mut url = Url::parse(&format!("{API_HOST}/x/polymer/web-dynamic/v1/opus/detail"))
        .map_err(|_| Error::UpstreamChanged)?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("id", id)
            .append_pair("features", "itemOpusStyle,htmlNewStyle")
            .append_pair("timezone_offset", "-480");
    }
    let cookie = merged_cookie(cookie, buvid);
    let referer = format!("https://www.bilibili.com/opus/{id}");
    api_get(client, url, cookie, &referer).await
}

pub async fn fetch_audio_info(
    client: &Client,
    sid: &str,
    cookie: Option<String>,
) -> Result<Vec<u8>> {
    let mut url = Url::parse(&format!("{WEB_HOST}/audio/music-service-c/web/song/info"))
        .map_err(|_| Error::UpstreamChanged)?;
    url.query_pairs_mut().append_pair("sid", sid);
    api_get(client, url, cookie, "https://www.bilibili.com/").await
}

pub async fn fetch_audio_url(
    client: &Client,
    sid: &str,
    cookie: Option<String>,
) -> Result<Vec<u8>> {
    let mut url = Url::parse(&format!("{API_HOST}/audio/music-service-c/web/url"))
        .map_err(|_| Error::UpstreamChanged)?;
    url.query_pairs_mut().append_pair("sid", sid);
    api_get(client, url, cookie, "https://www.bilibili.com/").await
}

async fn api_get(
    client: &Client,
    url: Url,
    cookie: Option<String>,
    referer: &str,
) -> Result<Vec<u8>> {
    let mut request = client
        .get(url)
        .header(ACCEPT, "application/json, text/plain, */*")
        .header(REFERER, referer);
    if let Some(cookie) = cookie
        .map(|value| normalize_cookie(&value))
        .filter(|value| !value.is_empty())
    {
        request = request.header(COOKIE, cookie);
    }
    let response = request.send().await.map_err(map_network_error)?;
    if response.status() == StatusCode::PRECONDITION_FAILED {
        return Err(Error::RateLimited);
    }
    map_status(response.status())?;
    read_limited(response, MAX_RESPONSE_BYTES).await
}

fn merged_cookie(base: Option<String>, buvid: &(String, String)) -> Option<String> {
    let extras = [("buvid3", buvid.0.as_str()), ("buvid4", buvid.1.as_str())];
    let mut pairs: Vec<(String, String)> = Vec::new();
    if let Some(base) = normalized_cookie(&base) {
        for part in base.split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let Some((key, value)) = part.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if extras.iter().any(|(name, _)| *name == key) {
                continue;
            }
            pairs.push((key.to_owned(), value.trim().to_owned()));
        }
    }
    for (name, value) in extras {
        if !value.is_empty() {
            pairs.push((name.to_owned(), value.to_owned()));
        }
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().to_string())
        .unwrap_or_else(|_| "0".into());
    pairs.push(("b_nut".into(), timestamp));
    Some(
        pairs
            .into_iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

fn normalized_cookie(cookie: &Option<String>) -> Option<String> {
    cookie
        .as_deref()
        .map(normalize_cookie)
        .filter(|value| !value.is_empty())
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
        StatusCode::FORBIDDEN | StatusCode::PRECONDITION_FAILED | StatusCode::TOO_MANY_REQUESTS => {
            Err(Error::RateLimited)
        }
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
