//! Parse Kuaishou HTML state (`__APOLLO_STATE__` / `INIT_STATE`) and GraphQL payloads.

use std::collections::HashSet;

use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaSource, MediaSourceKind, ResolvedPost, VideoCodec},
};

use super::REVIEWED_MEDIA_HOSTS;

/// Extracts the balanced JSON object following `marker` in an HTML page.
pub(super) fn extract_state_json(html: &str, marker: &str) -> Option<Value> {
    let marker_idx = html.find(marker)?;
    let rest = &html[marker_idx + marker.len()..];
    let brace_offset = rest.find('{')?;
    let slice = &rest[brace_offset..];
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escape = false;
    let mut quote = b'"';
    for (idx, byte) in slice.bytes().enumerate() {
        if in_string {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == quote {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' | b'\'' => {
                in_string = true;
                quote = byte;
            }
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return serde_json::from_str(&slice[..=idx]).ok();
                }
            }
            _ => {}
        }
    }
    None
}

/// Parses a Kuaishou HTML page carrying `window.__APOLLO_STATE__` or `window.INIT_STATE`.
pub(super) fn parse_html_post(photo_id: &str, html: &str) -> Result<ResolvedPost> {
    if let Some(apollo) = extract_state_json(html, "window.__APOLLO_STATE__")
        && let Ok(post) = parse_apollo_state(photo_id, &apollo)
    {
        return Ok(post);
    }
    if let Some(init_state) = extract_state_json(html, "window.INIT_STATE") {
        return parse_init_state(photo_id, &init_state);
    }
    Err(Error::UpstreamChanged)
}

pub(super) fn parse_apollo_state(photo_id: &str, state: &Value) -> Result<ResolvedPost> {
    let client = state
        .get("defaultClient")
        .and_then(Value::as_object)
        .ok_or(Error::UpstreamChanged)?;
    let photo = client
        .iter()
        .find_map(|(k, v)| k.starts_with("VisionVideoDetailPhoto:").then_some(v))
        .ok_or(Error::MediaUnavailable)?;
    parse_video_photo_object(photo_id, photo)
}

pub(super) fn parse_graphql_post(photo_id: &str, payload: &Value) -> Result<ResolvedPost> {
    if let Some(errors) = payload.get("errors").and_then(Value::as_array)
        && let Some(first_msg) = errors
            .first()
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
    {
        if first_msg.eq_ignore_ascii_case("Need captcha") {
            return Err(Error::RateLimited);
        }
        return Err(Error::UpstreamChanged);
    }
    let Some(data) = payload.get("data").filter(|v| !v.is_null()) else {
        return Err(Error::LoginRequired);
    };
    if data.get("result").and_then(Value::as_i64) == Some(400002) {
        return Err(Error::RateLimited);
    }
    let photo = data
        .pointer("/visionVideoDetail/photo")
        .filter(|v| v.is_object())
        .ok_or(Error::RateLimited)?;
    parse_video_photo_object(photo_id, photo)
}

fn parse_video_photo_object(photo_id: &str, photo: &Value) -> Result<ResolvedPost> {
    let title = photo
        .get("caption")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let cover_url = photo
        .get("coverUrl")
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https);

    let mut sources = Vec::new();
    let mut seen = HashSet::new();

    for manifest in [
        photo.get("manifestH265"),
        photo.pointer("/videoResource/h264"),
        photo.get("manifest"),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(sets) = manifest.get("adaptationSet").and_then(Value::as_array) {
            for set in sets {
                let duration = set
                    .get("duration")
                    .and_then(Value::as_u64)
                    .map(|ms| if ms > 10_000 { ms / 1000 } else { ms })
                    .filter(|s| *s > 0);
                if let Some(reps) = set.get("representation").and_then(Value::as_array) {
                    for rep in reps {
                        let codec = rep
                            .get("codecs")
                            .and_then(Value::as_str)
                            .map(|c| {
                                let lower = c.to_ascii_lowercase();
                                if lower.contains("265")
                                    || lower.contains("hevc")
                                    || lower.contains("hvc")
                                {
                                    VideoCodec::H265
                                } else if lower.contains("264") || lower.contains("avc") {
                                    VideoCodec::H264
                                } else {
                                    VideoCodec::Unknown
                                }
                            })
                            .unwrap_or(VideoCodec::Unknown);
                        let width = rep
                            .get("width")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())
                            .filter(|v| *v > 0);
                        let height = rep
                            .get("height")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())
                            .filter(|v| *v > 0);
                        let bitrate = rep.get("avgBitrate").and_then(Value::as_u64);
                        if let Some(url) = rep
                            .get("url")
                            .and_then(Value::as_str)
                            .and_then(parse_reviewed_https)
                            && seen.insert(url.clone())
                        {
                            sources.push(
                                MediaSource::new(url)
                                    .with_provenance(MediaSourceKind::Direct)
                                    .with_codec(codec)
                                    .with_dimensions(width, height)
                                    .with_bitrate_bps(bitrate)
                                    .with_duration_secs(duration)
                                    .with_thumb_url(cover_url.clone()),
                            );
                        }
                        if let Some(backups) = rep.get("backupUrl").and_then(Value::as_array) {
                            for b in backups {
                                if let Some(url) = b.as_str().and_then(parse_reviewed_https)
                                    && seen.insert(url.clone())
                                {
                                    sources.push(
                                        MediaSource::new(url)
                                            .with_provenance(MediaSourceKind::Derived)
                                            .with_codec(codec)
                                            .with_dimensions(width, height)
                                            .with_bitrate_bps(bitrate)
                                            .with_duration_secs(duration)
                                            .with_thumb_url(cover_url.clone()),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    for key in ["photoUrl", "photoH265Url"] {
        if let Some(url) = photo
            .get(key)
            .and_then(Value::as_str)
            .and_then(parse_reviewed_https)
            && seen.insert(url.clone())
        {
            sources.push(
                MediaSource::new(url)
                    .with_provenance(MediaSourceKind::Direct)
                    .with_thumb_url(cover_url.clone()),
            );
        }
    }

    if sources.is_empty() {
        return Err(Error::MediaUnavailable);
    }

    let primary = sources.remove(0);
    let canonical_url = Url::parse(&format!("https://www.kuaishou.com/short-video/{photo_id}"))
        .map_err(|_| Error::UpstreamChanged)?;
    Ok(ResolvedPost::new_video(
        PlatformId::Kuaishou,
        photo_id,
        canonical_url,
        title,
        cover_url,
        primary,
        sources,
    ))
}

pub(super) fn parse_init_state(photo_id: &str, state: &Value) -> Result<ResolvedPost> {
    if let Some(err_node) = find_nested_with_keys(state, &["result", "error_msg"])
        && let Some(code) = err_node.get("result").and_then(Value::as_i64)
        && code != 1
    {
        if matches!(code, 223 | 20113) {
            return Err(Error::NotFound);
        }
        return Err(Error::MediaUnavailable);
    }

    let payload = find_nested_with_keys(state, &["photo"]).ok_or(Error::MediaUnavailable)?;
    let photo = payload.get("photo").ok_or(Error::MediaUnavailable)?;
    let title = photo
        .get("caption")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let cover_url = first_url_from_list(photo.get("coverUrls"))
        .or_else(|| first_url_from_list(photo.get("webpCoverUrls")));

    let canonical_url = Url::parse(&format!("https://www.kuaishou.com/short-video/{photo_id}"))
        .map_err(|_| Error::UpstreamChanged)?;

    // Prefer video streams if present in mobile INIT_STATE.
    if let Some(mv_urls) = photo.get("mainMvUrls").and_then(Value::as_array) {
        let mut videos = Vec::new();
        let mut seen = HashSet::new();
        let duration = photo
            .get("duration")
            .and_then(Value::as_u64)
            .map(|ms| if ms > 10_000 { ms / 1000 } else { ms })
            .filter(|s| *s > 0);
        let width = photo
            .get("width")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        let height = photo
            .get("height")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        for item in mv_urls {
            let raw = item
                .as_str()
                .or_else(|| item.get("url").and_then(Value::as_str));
            if let Some(url) = raw.and_then(parse_reviewed_https)
                && seen.insert(url.clone())
            {
                videos.push(
                    MediaSource::new(url)
                        .with_provenance(MediaSourceKind::Direct)
                        .with_dimensions(width, height)
                        .with_duration_secs(duration)
                        .with_thumb_url(cover_url.clone()),
                );
            }
        }
        if !videos.is_empty() {
            let primary = videos.remove(0);
            return Ok(ResolvedPost::new_video(
                PlatformId::Kuaishou,
                photo_id,
                canonical_url,
                title,
                cover_url,
                primary,
                videos,
            ));
        }
    }

    // Otherwise extract photo atlas images.
    let atlas = photo
        .pointer("/ext_params/atlas")
        .or_else(|| payload.get("atlas"));
    let mut images = Vec::new();
    let mut seen = HashSet::new();
    if let Some(atlas) = atlas {
        let cdn = atlas
            .get("cdn")
            .and_then(|v| {
                v.as_str()
                    .or_else(|| v.as_array().and_then(|a| a.first()).and_then(Value::as_str))
            })
            .or_else(|| atlas.pointer("/cdnList/0/cdn").and_then(Value::as_str));
        let sizes = atlas.get("size").and_then(Value::as_array);
        if let Some(list) = atlas.get("list").and_then(Value::as_array) {
            for (idx, entry) in list.iter().enumerate() {
                let Some(path) = entry.as_str() else {
                    continue;
                };
                let full = build_atlas_url(cdn, path);
                let Some(url) = full.as_deref().and_then(parse_reviewed_https) else {
                    continue;
                };
                if !seen.insert(url.clone()) {
                    continue;
                }
                let size_obj = sizes.and_then(|s| s.get(idx));
                let width = size_obj
                    .and_then(|s| s.get("w"))
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|v| *v > 0);
                let height = size_obj
                    .and_then(|s| s.get("h"))
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|v| *v > 0);
                images.push(
                    MediaSource::new(url)
                        .with_provenance(MediaSourceKind::Direct)
                        .with_dimensions(width, height),
                );
            }
        }
    }

    if images.is_empty()
        && let Some(cover) = cover_url.clone()
    {
        images.push(MediaSource::new(cover).with_provenance(MediaSourceKind::Direct));
    }
    if images.is_empty() {
        return Err(Error::MediaUnavailable);
    }

    ResolvedPost::new_image_set(
        PlatformId::Kuaishou,
        photo_id,
        canonical_url,
        title,
        cover_url.or_else(|| images.first().map(|s| s.url.clone())),
        images,
    )
}

fn find_nested_with_keys<'a>(root: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(node) = stack.pop() {
        visited += 1;
        if visited > 4_096 {
            return None;
        }
        match node {
            Value::Object(map) => {
                if keys.iter().all(|k| map.contains_key(*k)) {
                    return Some(node);
                }
                for value in map.values() {
                    if value.is_object() || value.is_array() {
                        stack.push(value);
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    if item.is_object() || item.is_array() {
                        stack.push(item);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn build_atlas_url(cdn: Option<&str>, path: &str) -> Option<String> {
    let trimmed = path.trim().replace("\\u002F", "/");
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return Some(trimmed);
    }
    if trimmed.starts_with("//") {
        return Some(format!("https:{trimmed}"));
    }
    let cdn = cdn?.trim().trim_end_matches('/');
    if cdn.is_empty() {
        return None;
    }
    let host = if cdn.starts_with("http://") || cdn.starts_with("https://") {
        cdn.to_owned()
    } else {
        format!("https://{cdn}")
    };
    Some(format!("{host}/{}", trimmed.trim_start_matches('/')))
}

fn first_url_from_list(value: Option<&Value>) -> Option<Url> {
    let val = value?;
    if let Some(raw) = val.as_str() {
        return parse_reviewed_https(raw);
    }
    for item in val.as_array()? {
        let raw = item
            .as_str()
            .or_else(|| item.get("url").and_then(Value::as_str));
        if let Some(url) = raw.and_then(parse_reviewed_https) {
            return Some(url);
        }
    }
    None
}

fn parse_reviewed_https(raw: &str) -> Option<Url> {
    let cleaned = raw.trim().replace("\\u002F", "/");
    let normalized = if cleaned.starts_with("//") {
        format!("https:{cleaned}")
    } else {
        cleaned
    };
    let mut url = Url::parse(&normalized).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS).then_some(url)
}
