//! Decode Toutiao play tokens and select the best VOD play info.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, REFERER, USER_AGENT},
};
use serde_json::Value;
use url::Url;

use crate::{
    Error, Result,
    media::host::is_reviewed_https_url,
    platforms::util::{map_network_error, read_body_limited},
};

use super::hosts::{REVIEWED_MEDIA_HOSTS, USER_AGENT_VALUE};

const VOD_API: &str = "https://vod.bytedanceapi.com/";
const REFERER_VALUE: &str = "https://www.toutiao.com/";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_MEDIA_URL_LEN: usize = 4096;

pub(super) struct PlayInfo {
    pub(super) url: Url,
    pub(super) width: Option<u32>,
    pub(super) height: Option<u32>,
    pub(super) size: Option<u64>,
}

pub(super) async fn fetch_best_play_info(client: &Client, token: &str) -> Result<PlayInfo> {
    let play_info_token = decode_play_info_token(token)?;
    let url =
        Url::parse(&format!("{VOD_API}?{play_info_token}")).map_err(|_| Error::UpstreamChanged)?;
    let response = client
        .get(url)
        .header(ACCEPT, "application/json, text/plain, */*")
        .header(REFERER, REFERER_VALUE)
        .header(USER_AGENT, USER_AGENT_VALUE)
        .send()
        .await
        .map_err(|error| map_network_error(&error, "今日頭條影片請求逾時", "無法連線今日頭條"))?;
    map_status(response.status())?;
    let bytes = read_body_limited(response, MAX_RESPONSE_BYTES, |error| {
        map_network_error(error, "今日頭條影片請求逾時", "無法連線今日頭條")
    })
    .await?;
    let payload: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
    if let Some(error) = payload
        .get("ResponseMetadata")
        .and_then(|metadata| metadata.get("Error"))
    {
        return Err(map_vod_error(error));
    }
    let play_infos = payload
        .get("Result")
        .and_then(|result| result.get("Data"))
        .and_then(|data| data.get("PlayInfoList"))
        .and_then(Value::as_array)
        .ok_or(Error::UpstreamChanged)?;
    if play_infos.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let best = select_best(play_infos).ok_or(Error::UpstreamChanged)?;
    let raw_url = best
        .get("MainPlayUrl")
        .and_then(Value::as_str)
        .ok_or(Error::UpstreamChanged)?;
    let url = reviewed_media_url(raw_url).ok_or(Error::MediaUnavailable)?;
    Ok(PlayInfo {
        url,
        width: nonzero(best.get("Width").and_then(Value::as_u64)),
        height: nonzero(best.get("Height").and_then(Value::as_u64)),
        size: best
            .get("Size")
            .and_then(Value::as_u64)
            .filter(|size| *size > 0),
    })
}

pub(super) fn decode_play_info_token(token: &str) -> Result<String> {
    let token = token.trim().trim_end_matches('=');
    let bytes = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| Error::UpstreamChanged)?;
    let payload: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
    payload
        .get("GetPlayInfoToken")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .ok_or(Error::UpstreamChanged)
}

pub(super) fn select_best(play_infos: &[Value]) -> Option<&Value> {
    play_infos.iter().max_by_key(|item| {
        (
            item.get("Height").and_then(Value::as_u64).unwrap_or(0),
            item.get("Size").and_then(Value::as_u64).unwrap_or(0),
        )
    })
}

pub(super) fn map_vod_error(error: &Value) -> Error {
    let message = match error {
        Value::String(message) => message.as_str(),
        Value::Object(_) => error
            .get("Message")
            .or_else(|| error.get("message"))
            .or_else(|| error.get("ErrorMessage"))
            .or_else(|| error.get("Code"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        _ => "",
    };
    let lower = message.to_ascii_lowercase();
    if lower.contains("notfound")
        || lower.contains("not found")
        || lower.contains("nosuch")
        || message.contains("不存在")
    {
        Error::NotFound
    } else if lower.contains("accessdenied")
        || lower.contains("forbidden")
        || lower.contains("permission")
    {
        Error::MediaUnavailable
    } else {
        Error::UpstreamChanged
    }
}

fn reviewed_media_url(raw: &str) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_MEDIA_URL_LEN {
        return None;
    }
    let mut url = Url::parse(raw).ok()?;
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    url.set_fragment(None);
    if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
        return None;
    }
    if !is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS) {
        if let Some(host) = url.host_str() {
            tracing::debug!(host, "skipping unreviewed Toutiao media host");
        }
        return None;
    }
    Some(url)
}

fn nonzero(value: Option<u64>) -> Option<u32> {
    value
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
}

fn map_status(status: StatusCode) -> Result<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        status if status.is_redirection() => Err(Error::UpstreamChanged),
        status => Err(Error::Network(format!("上游回傳 HTTP {}", status.as_u16()))),
    }
}
