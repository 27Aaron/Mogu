//! Map embedded Douyin page data into the shared media model.

use std::collections::HashSet;

use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost, VideoCodec},
};

use super::REVIEWED_MEDIA_HOSTS;

pub(super) fn parse_router_data(html: &str) -> Result<Value> {
    parse_script_json_assignment(html, "window._ROUTER_DATA")
}

pub(super) fn parse_any_page_data(html: &str) -> Result<Value> {
    for marker in [
        "window._ROUTER_DATA",
        "window.__RENDER_DATA__",
        "window.RENDER_DATA",
    ] {
        if let Ok(value) = parse_script_json_assignment(html, marker) {
            return Ok(value);
        }
    }
    Err(Error::UpstreamChanged)
}

fn parse_script_json_assignment(html: &str, marker: &str) -> Result<Value> {
    // Scan assignments and let the JSON parser handle nesting.
    for (marker_at, _) in html.match_indices(marker) {
        let after_marker = html[marker_at + marker.len()..].trim_start();
        let Some(after_eq) = after_marker.strip_prefix('=') else {
            continue;
        };
        let after_eq = after_eq.trim_start();
        let Some(script_end) = after_eq.find("</script>") else {
            continue;
        };
        let mut json_slice = after_eq[..script_end].trim();
        if let Some(stripped) = json_slice.strip_suffix(';') {
            json_slice = stripped.trim();
        }
        if let Some(value) = parse_embedded_json(json_slice) {
            return Ok(value);
        }
    }
    Err(Error::UpstreamChanged)
}

fn parse_embedded_json(raw: &str) -> Option<Value> {
    if raw.starts_with('{') {
        return serde_json::from_str(raw).ok();
    }
    if !raw
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("%7b"))
    {
        return None;
    }

    // Decode legacy form-encoded payloads with URL semantics.
    let encoded = format!("value={raw}");
    let decoded = url::form_urlencoded::parse(encoded.as_bytes())
        .find(|(key, _)| key == "value")?
        .1;
    serde_json::from_str(&decoded).ok()
}

pub(super) fn build_post_from_router(aweme_id: &str, router: &Value) -> Result<ResolvedPost> {
    // `~1` escapes the slash in JSON Pointer.
    let page = router
        .pointer("/loaderData/video_(id)~1page")
        .ok_or(Error::UpstreamChanged)?;
    let video_info = page.get("videoInfoRes").ok_or(Error::UpstreamChanged)?;

    if let Some(filter_list) = video_info.get("filter_list").and_then(Value::as_array)
        && !filter_list.is_empty()
    {
        let reason = filter_list
            .first()
            .and_then(|item| item.get("filter_reason"))
            .and_then(Value::as_str)
            .unwrap_or("");
        // "NOT_EXIST", "DELETE", and "story_25_filter" are verbatim upstream
        // filter reasons; do not translate them or the check stops matching.
        return if reason.contains("NOT_EXIST") || reason.contains("DELETE") {
            Err(Error::NotFound)
        } else {
            Err(Error::MediaUnavailable)
        };
    }

    let item = video_info
        .get("item_list")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .ok_or(Error::NotFound)?;
    build_post_from_item(aweme_id, item)
}

/// Classifies a detail payload that carried no aweme.
pub(super) fn classify_detail_error(payload: &Value) -> Error {
    if let Some(reason) = payload
        .pointer("/filter_detail/filter_reason")
        .and_then(Value::as_str)
    {
        // "NOT_EXIST", "DELETE", and "story_25_filter" are verbatim upstream
        // filter reasons; do not translate them or the check stops matching.
        if reason.contains("NOT_EXIST") || reason.contains("DELETE") {
            return Error::NotFound;
        }
        if !reason.is_empty() {
            return Error::MediaUnavailable;
        }
    }
    let status_msg = payload
        .get("status_msg")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let lowered = status_msg.to_ascii_lowercase();
    // "不存在", "删除", "not exist", and "not found" are verbatim upstream
    // messages; do not translate them or the check stops matching live payloads.
    if lowered.contains("not exist")
        || lowered.contains("not found")
        || status_msg.contains("不存在")
        || status_msg.contains("删除")
    {
        Error::NotFound
    } else if payload.get("status_code").and_then(Value::as_i64) == Some(0) {
        Error::MediaUnavailable
    } else {
        Error::UpstreamChanged
    }
}

pub(super) fn build_post_from_aweme_detail(
    aweme_id: &str,
    payload: &Value,
) -> Result<ResolvedPost> {
    let item = payload
        .get("aweme_detail")
        .filter(|value| !value.is_null())
        .ok_or_else(|| classify_detail_error(payload))?;
    build_post_from_item(aweme_id, item)
}

fn build_post_from_item(aweme_id: &str, item: &Value) -> Result<ResolvedPost> {
    let post_id = canonical_post_id(aweme_id, item)?;

    let title = item
        .get("desc")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);

    let canonical_url = Url::parse(&format!("https://www.douyin.com/video/{post_id}"))
        .map_err(|_| Error::UpstreamChanged)?;

    if let Some(items) = collect_image_items(item) {
        let cover_url = items.iter().find_map(|entry| match entry {
            MediaItem::Image { source } | MediaItem::Animation { source } => {
                Some(source.url.clone())
            }
            MediaItem::LivePhoto { image, .. } => Some(image.url.clone()),
            MediaItem::Video { primary, .. } => primary.thumb_url.clone(),
            MediaItem::Audio { .. } => None,
        });
        let all_static_images = items
            .iter()
            .all(|entry| matches!(entry, MediaItem::Image { .. }));
        if all_static_images {
            let images = items
                .into_iter()
                .filter_map(|entry| match entry {
                    MediaItem::Image { source } => Some(source),
                    _ => None,
                })
                .collect();
            return ResolvedPost::new_image_set(
                PlatformId::Douyin,
                post_id,
                canonical_url,
                title,
                cover_url,
                images,
            );
        }
        return ResolvedPost::new_mixed(
            PlatformId::Douyin,
            post_id,
            canonical_url,
            title,
            cover_url,
            items,
        );
    }

    let video = item.get("video").ok_or(Error::MediaUnavailable)?;
    let mut sources = collect_video_sources(video)?;
    let duration_secs = video_duration_secs(video);
    let cover_url = pick_cover_url(video);
    for source in &mut sources {
        source.duration_secs = duration_secs;
        source.thumb_url = cover_url.clone();
    }
    let primary = sources.remove(0);
    Ok(ResolvedPost::new_video(
        PlatformId::Douyin,
        post_id,
        canonical_url,
        title,
        cover_url,
        primary,
        sources,
    ))
}

/// Returns the id that names the post and its canonical URL: the one that was
/// requested, so an upstream answer cannot rename the post to another id.
///
/// The upstream id is never used, but it is still checked: it must be
/// digits-only like the ids extracted from share links, because a payload
/// carrying anything else (such as `7/../x?y=1#z`) is not one this code
/// understands. An absent or empty upstream id carries nothing to check.
fn canonical_post_id(requested: &str, item: &Value) -> Result<String> {
    let upstream = item
        .get("aweme_id")
        .and_then(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .or_else(|| value.as_u64().map(|number| number.to_string()))
        })
        .filter(|value| !value.is_empty());
    if upstream.is_some_and(|id| !is_aweme_id(&id)) || !is_aweme_id(requested) {
        return Err(Error::UpstreamChanged);
    }
    Ok(requested.to_owned())
}

fn is_aweme_id(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn collect_image_items(item: &Value) -> Option<Vec<MediaItem>> {
    let images = item
        .get("images")
        .and_then(Value::as_array)
        .filter(|images| !images.is_empty())
        .or_else(|| {
            item.pointer("/image_post_info/images")
                .and_then(Value::as_array)
                .filter(|images| !images.is_empty())
        })?;
    let mut seen = HashSet::with_capacity(images.len());
    let mut items = Vec::with_capacity(images.len());
    for image in images {
        let display_image = image.get("display_image");
        let width = image
            .get("width")
            .or_else(|| display_image.and_then(|display| display.get("width")))
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok());
        let height = image
            .get("height")
            .or_else(|| display_image.and_then(|display| display.get("height")))
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok());

        let still_url = [
            image.get("url_list"),
            image.pointer("/display_image/url_list"),
        ]
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .find_map(|url_list| {
            url_list
                .iter()
                .filter_map(Value::as_str)
                .rev()
                .filter_map(|raw| Url::parse(raw).ok())
                .find(|url| is_reviewed_https_url(url, REVIEWED_MEDIA_HOSTS))
        });

        // Live photo entries embed a companion `video` object alongside the still frame.
        if let Some(video_obj) = image.get("video").filter(|v| v.is_object())
            && let Ok(mut video_sources) = collect_video_sources(video_obj)
        {
            let duration_secs = video_duration_secs(video_obj);
            let thumb = still_url.clone().or_else(|| pick_cover_url(video_obj));
            for source in &mut video_sources {
                source.duration_secs = duration_secs;
                source.thumb_url = thumb.clone();
            }
            let primary_video = video_sources.remove(0);
            if let Some(still) = thumb {
                if !seen.insert(still.clone()) && !seen.insert(primary_video.url.clone()) {
                    continue;
                }
                let still_source = MediaSource {
                    url: still,
                    codec: VideoCodec::Unknown,
                    provenance: MediaSourceKind::Direct,
                    width: width.or(primary_video.width),
                    height: height.or(primary_video.height),
                    size_hint: None,
                    decode_key: None,
                    label: crate::model::resolution_tier_label(
                        width.or(primary_video.width),
                        height.or(primary_video.height),
                    )
                    .map(str::to_owned),
                    bitrate_bps: None,
                    duration_secs: None,
                    thumb_url: None,
                };
                items.push(MediaItem::live_photo(still_source, primary_video));
                continue;
            }
            if seen.insert(primary_video.url.clone()) {
                items.push(MediaItem::Video {
                    primary: primary_video,
                    fallbacks: video_sources,
                });
            }
            continue;
        }

        let Some(url) = still_url else {
            continue;
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        items.push(MediaItem::Image {
            source: MediaSource {
                url,
                codec: VideoCodec::Unknown,
                provenance: MediaSourceKind::Direct,
                width,
                height,
                size_hint: None,
                decode_key: None,
                label: crate::model::resolution_tier_label(width, height).map(str::to_owned),
                bitrate_bps: None,
                duration_secs: None,
                thumb_url: None,
            },
        });
    }
    (!items.is_empty()).then_some(items)
}

fn video_duration_secs(video: &Value) -> Option<u64> {
    let raw = video.get("duration").and_then(Value::as_u64)?;
    if raw == 0 {
        return None;
    }
    // Upstream reports milliseconds when >= 1000.
    Some(if raw >= 1000 { raw / 1000 } else { raw })
}

/// Collects video sources in descending quality order.
fn collect_video_sources(video: &Value) -> Result<Vec<MediaSource>> {
    let mut ranked = Vec::new();

    if let Some(bit_rates) = video.get("bit_rate").and_then(Value::as_array) {
        for item in bit_rates {
            let play = item.get("play_addr").unwrap_or(item);
            let score = quality_score(item, play);
            let bitrate = item.get("bit_rate").and_then(Value::as_u64);
            let label = gear_label(item, play);
            let codec = codec_from_bitrate_item(item);
            for mut source in play_addr_sources(play) {
                source.bitrate_bps = bitrate;
                source.label = label.clone();
                if source.codec == VideoCodec::Unknown {
                    source.codec = codec;
                }
                ranked.push((score, source));
            }
        }
    }

    if ranked.is_empty()
        && let Some(play_addr) = video.get("play_addr")
    {
        for mut source in play_addr_sources(play_addr) {
            source.label = crate::model::resolution_tier_label(source.width, source.height)
                .map(str::to_owned)
                .or_else(|| Some("web".into()));
            ranked.push(((0, 0, 0), source));
        }
    }

    if ranked.is_empty()
        && let Some(uri) = video
            .pointer("/play_addr/uri")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty() && value.len() <= 4_096)
    {
        let width = video
            .pointer("/play_addr/width")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok());
        let height = video
            .pointer("/play_addr/height")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok());
        let mut url = Url::parse("https://www.douyin.com/aweme/v1/play/")
            .map_err(|_| Error::UpstreamChanged)?;
        url.query_pairs_mut()
            .append_pair("video_id", uri)
            .append_pair("ratio", "720p")
            .append_pair("line", "0");
        ranked.push((
            (0, 0, 0),
            MediaSource {
                url,
                codec: VideoCodec::Unknown,
                provenance: MediaSourceKind::Direct,
                width,
                height,
                size_hint: None,
                decode_key: None,
                label: Some("720p".into()),
                bitrate_bps: None,
                duration_secs: None,
                thumb_url: None,
            },
        ));
    }

    ranked.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    let mut seen = HashSet::with_capacity(ranked.len());
    let mut sources = Vec::with_capacity(ranked.len());
    for (_, source) in ranked {
        if seen.insert(source.url.clone()) {
            sources.push(source);
        }
    }
    if sources.is_empty() {
        Err(Error::MediaUnavailable)
    } else {
        Ok(sources)
    }
}

fn quality_score(item: &Value, play: &Value) -> (u64, u64, u64) {
    let width = play.get("width").and_then(Value::as_u64).unwrap_or(0);
    let height = play.get("height").and_then(Value::as_u64).unwrap_or(0);
    let size = play.get("data_size").and_then(Value::as_u64).unwrap_or(0);
    let bitrate = item.get("bit_rate").and_then(Value::as_u64).unwrap_or(0);
    (width.saturating_mul(height), bitrate, size)
}

/// Collects the primary URL and every reviewed CDN mirror for one play address.
fn play_addr_sources(play_addr: &Value) -> Vec<MediaSource> {
    let Some(urls) = play_addr.get("url_list").and_then(Value::as_array) else {
        return Vec::new();
    };
    let width = play_addr
        .get("width")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok());
    let height = play_addr
        .get("height")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok());
    let size_hint = play_addr.get("data_size").and_then(Value::as_u64);
    let label = crate::model::resolution_tier_label(width, height).map(str::to_owned);
    let mut seen = HashSet::with_capacity(urls.len());
    urls.iter()
        .filter_map(Value::as_str)
        .filter(|raw| !raw.is_empty())
        .filter_map(|raw| Url::parse(raw).ok())
        .map(remove_video_watermark)
        .filter(|url| is_reviewed_https_url(url, REVIEWED_MEDIA_HOSTS))
        .filter(|url| seen.insert(url.clone()))
        .map(|url| MediaSource {
            url,
            codec: VideoCodec::Unknown,
            provenance: MediaSourceKind::Direct,
            width,
            height,
            size_hint,
            decode_key: None,
            label: label.clone(),
            bitrate_bps: None,
            duration_secs: None,
            thumb_url: None,
        })
        .collect()
}

fn gear_label(item: &Value, play: &Value) -> Option<String> {
    for key in ["gear_name", "quality_type", "quality"] {
        if let Some(raw) = item
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Some(raw.to_owned());
        }
        if let Some(n) = item
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            && let Some(tier) = crate::model::resolution_tier_label(Some(n), None)
        {
            return Some(tier.to_owned());
        }
    }
    let width = play
        .get("width")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok());
    let height = play
        .get("height")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok());
    crate::model::resolution_tier_label(width, height).map(str::to_owned)
}

fn codec_from_bitrate_item(item: &Value) -> VideoCodec {
    let h265 = item
        .get("is_h265")
        .and_then(Value::as_u64)
        .map(|value| value != 0)
        .or_else(|| item.get("is_h265").and_then(Value::as_bool))
        .unwrap_or(false);
    let bytevc1 = item
        .get("is_bytevc1")
        .and_then(Value::as_u64)
        .map(|value| value != 0)
        .or_else(|| item.get("is_bytevc1").and_then(Value::as_bool))
        .unwrap_or(false);
    if h265 || bytevc1 {
        VideoCodec::H265
    } else {
        VideoCodec::Unknown
    }
}

pub(super) fn remove_video_watermark(mut url: Url) -> Url {
    if !url.path().split('/').any(|segment| segment == "playwm") {
        return url;
    }
    let clean_path = url
        .path()
        .split('/')
        .map(|segment| if segment == "playwm" { "play" } else { segment })
        .collect::<Vec<_>>()
        .join("/");
    url.set_path(&clean_path);
    url
}

fn pick_cover_url(video: &Value) -> Option<Url> {
    [video.get("cover"), video.get("origin_cover")]
        .into_iter()
        .flatten()
        .filter_map(|cover| cover.get("url_list").and_then(Value::as_array))
        .find_map(|urls| {
            urls.iter()
                .filter_map(Value::as_str)
                .rev()
                .filter_map(|raw| Url::parse(raw).ok())
                .find(|url| is_reviewed_https_url(url, REVIEWED_MEDIA_HOSTS))
        })
}
