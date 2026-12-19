//! Map the Pipix page payload into normalized posts.

use percent_encoding::percent_decode_str;
use scraper::{Html, Selector};
use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaSource, MediaSourceKind, ResolvedPost, VideoCodec},
    platforms::util::normalize_whitespace,
};

use super::hosts::REVIEWED_MEDIA_HOSTS;

const MAX_MEDIA_URL_LEN: usize = 4096;

pub(super) fn build_post(html: &str, canonical_url: Url, post_id: String) -> Result<ResolvedPost> {
    let payload = extract_render_data(html)?;
    let data = parse_render_payload(&payload)?;
    let item = data
        .get("ppxItemDetail")
        .and_then(|detail| detail.get("item"))
        .ok_or(Error::UpstreamChanged)?;
    let item_type = item
        .get("item_type")
        .and_then(Value::as_i64)
        .ok_or(Error::UpstreamChanged)?;
    let title = item
        .get("content")
        .and_then(Value::as_str)
        .and_then(normalize_whitespace);

    match item_type {
        1 => build_image_post(item, canonical_url, post_id, title),
        2 => build_video_post(item, canonical_url, post_id, title),
        _ => Err(Error::UpstreamChanged),
    }
}

fn build_image_post(
    item: &Value,
    canonical_url: Url,
    post_id: String,
    title: Option<String>,
) -> Result<ResolvedPost> {
    let downloads = item
        .get("cover")
        .and_then(|cover| cover.get("download_list"))
        .and_then(Value::as_array)
        .ok_or(Error::UpstreamChanged)?;
    let images = collect_images(downloads, &canonical_url);
    if images.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let cover_url = images.first().map(|image| image.url.clone());
    let sources = images;
    ResolvedPost::new_image_set(
        PlatformId::Pipix,
        post_id,
        canonical_url,
        title,
        cover_url,
        sources,
    )
}

fn build_video_post(
    item: &Value,
    canonical_url: Url,
    post_id: String,
    title: Option<String>,
) -> Result<ResolvedPost> {
    let video_download = item
        .get("video")
        .and_then(|video| video.get("video_download"))
        .ok_or(Error::UpstreamChanged)?;
    let url_list = video_download
        .get("url_list")
        .and_then(Value::as_array)
        .ok_or(Error::UpstreamChanged)?;
    if url_list.is_empty() {
        return Err(Error::UpstreamChanged);
    }
    // The list holds CDN mirrors of one file: the first reviewed mirror is
    // the primary source and the remaining ones are its fallbacks.
    let video_urls = reviewed_video_urls(url_list, &canonical_url);
    let Some((primary, mirrors)) = video_urls.split_first() else {
        return Err(Error::MediaUnavailable);
    };
    let cover_url = video_cover(video_download, item, &canonical_url);
    let duration_secs = video_download
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|secs| *secs > 0.0)
        .map(|secs| secs.round() as u64);
    let source = |url: &Url| MediaSource {
        url: url.clone(),
        codec: VideoCodec::Unknown,
        provenance: MediaSourceKind::Direct,
        width: media_dimension(video_download, "width"),
        height: media_dimension(video_download, "height"),
        size_hint: None,
        decode_key: None,
        label: None,
        bitrate_bps: None,
        duration_secs,
        thumb_url: cover_url.clone(),
    };
    let primary_src = source(primary);
    let fallback_srcs = mirrors.iter().map(source).collect();
    Ok(ResolvedPost::new_video(
        PlatformId::Pipix,
        post_id,
        canonical_url,
        title,
        cover_url,
        primary_src,
        fallback_srcs,
    ))
}

fn reviewed_video_urls(url_list: &[Value], base: &Url) -> Vec<Url> {
    let mut urls = Vec::<Url>::new();
    for entry in url_list {
        let Some(url) = entry
            .get("url")
            .and_then(Value::as_str)
            .and_then(|raw| reviewed_media_url(raw, base))
        else {
            continue;
        };
        if urls.iter().any(|existing| existing == &url) {
            continue;
        }
        urls.push(url);
    }
    urls
}

fn video_cover(video_download: &Value, item: &Value, base: &Url) -> Option<Url> {
    video_download
        .get("cover_image")
        .and_then(download_list_first)
        .and_then(|raw| reviewed_media_url(raw, base))
        .or_else(|| {
            item.get("cover")
                .and_then(download_list_first)
                .and_then(|raw| reviewed_media_url(raw, base))
        })
}

fn download_list_first(value: &Value) -> Option<&str> {
    value
        .get("download_list")?
        .as_array()?
        .first()?
        .get("url")?
        .as_str()
}

fn collect_images(downloads: &[Value], base: &Url) -> Vec<MediaSource> {
    let mut images = Vec::<MediaSource>::new();
    for entry in downloads {
        let Some(url) = entry
            .get("url")
            .and_then(Value::as_str)
            .and_then(|raw| reviewed_media_url(raw, base))
        else {
            continue;
        };
        if images.iter().any(|existing| existing.url == url) {
            continue;
        }
        images.push(image_source(url));
    }
    images
}

fn extract_render_data(html: &str) -> Result<String> {
    static RENDER_DATA_SELECTOR: std::sync::LazyLock<Selector> = std::sync::LazyLock::new(|| {
        Selector::parse("script#RENDER_DATA").expect("constant Pipix selector must compile")
    });
    let document = Html::parse_document(html);
    let script = document
        .select(&RENDER_DATA_SELECTOR)
        .next()
        .ok_or(Error::UpstreamChanged)?;
    let payload = script.text().collect::<String>();
    if payload.trim().is_empty() {
        return Err(Error::UpstreamChanged);
    }
    Ok(payload)
}

/// Live pages percent-encode the payload. The text is tried as plain JSON
/// first so a page that embeds raw JSON is not corrupted wherever it carries a
/// literal `%xx` sequence.
fn parse_render_payload(payload: &str) -> Result<Value> {
    if let Ok(data) = serde_json::from_str(payload) {
        return Ok(data);
    }
    let decoded = percent_decode_str(payload)
        .decode_utf8()
        .map_err(|_| Error::UpstreamChanged)?;
    serde_json::from_str(&decoded).map_err(|_| Error::UpstreamChanged)
}

fn media_dimension(value: &Value, key: &str) -> Option<u32> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
}

/// Resolves protocol-relative or plain-HTTP media URLs against the item page,
/// upgrades HTTP, and checks the reviewed allowlist. Only the host is logged.
fn reviewed_media_url(raw: &str, base: &Url) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_MEDIA_URL_LEN {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("data:") || lower.starts_with("javascript:") {
        return None;
    }

    let mut url = base.join(raw).ok()?;
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    url.set_fragment(None);
    if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
        return None;
    }
    if !is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS) {
        if let Some(host) = url.host_str() {
            tracing::debug!(host, "skipping unreviewed Pipix media host");
        }
        return None;
    }
    Some(url)
}

fn image_source(url: Url) -> MediaSource {
    MediaSource {
        url,
        codec: VideoCodec::Unknown,
        provenance: MediaSourceKind::Direct,
        width: None,
        height: None,
        size_hint: None,
        decode_key: None,
        label: None,
        bitrate_bps: None,
        duration_secs: None,
        thumb_url: None,
    }
}
