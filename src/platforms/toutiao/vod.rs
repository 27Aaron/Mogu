//! Decode Toutiao play tokens and select the best VOD play info.

use std::{cmp::Reverse, collections::HashSet};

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
    model::{MediaSource, MediaSourceKind, VideoCodec},
    platforms::util::{map_network_error, read_body_limited},
};

use super::hosts::{REVIEWED_MEDIA_HOSTS, USER_AGENT_VALUE};

const VOD_API: &str = "https://vod.bytedanceapi.com/";
const REFERER_VALUE: &str = "https://www.toutiao.com/";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_MEDIA_URL_LEN: usize = 4096;

/// Play sources of one video on reviewed hosts.
pub(super) struct PlayInfo {
    pub(super) url: Url,
    pub(super) width: Option<u32>,
    pub(super) height: Option<u32>,
    pub(super) size: Option<u64>,
    /// Other reviewed sources of the same video, best first.
    pub(super) fallbacks: Vec<MediaSource>,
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
        .map_err(|error| {
            map_network_error(
                &error,
                crate::i18n::t("platform.toutiao.video_request_timeout"),
                &crate::platforms::util::err_connect_failed(crate::PlatformId::Toutiao),
            )
        })?;
    map_status(response.status())?;
    let bytes = read_body_limited(response, MAX_RESPONSE_BYTES, |error| {
        map_network_error(
            error,
            crate::i18n::t("platform.toutiao.video_request_timeout"),
            &crate::platforms::util::err_connect_failed(crate::PlatformId::Toutiao),
        )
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
    select_reviewed(play_infos).ok_or(Error::MediaUnavailable)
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

/// One reviewed candidate together with the quality it is ranked by.
struct Candidate {
    height: u64,
    size: u64,
    source: MediaSource,
}

/// Picks the best source on a reviewed host. Candidates are gathered in
/// upstream order from each entry's `MainPlayUrl` and then its
/// `BackupPlayUrl`, and unreviewed hosts are dropped *before* any ranking, so
/// the best entry cannot hide a reviewed one behind an unreviewed cluster.
/// Every other reviewed candidate is returned as a fallback, best first.
///
/// Returns `None` when no candidate is on a reviewed host.
pub(super) fn select_reviewed(play_infos: &[Value]) -> Option<PlayInfo> {
    let mut candidates = Vec::<Candidate>::new();
    let mut seen = HashSet::new();
    for entry in play_infos {
        let height = entry.get("Height").and_then(Value::as_u64).unwrap_or(0);
        let size = entry.get("Size").and_then(Value::as_u64).unwrap_or(0);
        for key in ["MainPlayUrl", "BackupPlayUrl"] {
            let Some(raw) = entry.get(key).and_then(Value::as_str) else {
                continue;
            };
            let Some(url) = reviewed_media_url(raw) else {
                continue;
            };
            if !seen.insert(url.clone()) {
                continue;
            }
            candidates.push(Candidate {
                height,
                size,
                source: MediaSource {
                    url,
                    codec: VideoCodec::Unknown,
                    provenance: MediaSourceKind::Direct,
                    width: nonzero(entry.get("Width").and_then(Value::as_u64)),
                    height: nonzero(entry.get("Height").and_then(Value::as_u64)),
                    size_hint: (size > 0).then_some(size),
                    decode_key: None,
                    label: None,
                    bitrate_bps: None,
                    duration_secs: None,
                    thumb_url: None,
                },
            });
        }
    }

    // `max_by_key` keeps the last maximum; the reversed index keeps the first,
    // so an entry's main URL wins against its own backup of equal quality.
    let best = candidates
        .iter()
        .enumerate()
        .max_by_key(|(index, candidate)| (candidate.height, candidate.size, Reverse(*index)))
        .map(|(index, _)| index)?;
    let best = candidates.remove(best);
    // A stable sort keeps upstream order between candidates of equal quality.
    candidates.sort_by_key(|candidate| Reverse((candidate.height, candidate.size)));
    Some(PlayInfo {
        url: best.source.url,
        width: best.source.width,
        height: best.source.height,
        size: best.source.size_hint,
        fallbacks: candidates
            .into_iter()
            .map(|candidate| candidate.source)
            .collect(),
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
    // "不存在" is a verbatim upstream message; do not translate it or the
    // check stops matching live payloads.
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
        status => Err(crate::platforms::util::err_upstream_http(status.as_u16())),
    }
}
