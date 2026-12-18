//! Parse TikTok `__UNIVERSAL_DATA_FOR_REHYDRATION__` and `yt-dlp` metadata into posts.

use std::collections::HashSet;

use regex::Regex;
use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::{YtDlpInfo, host::is_reviewed_https_url},
    model::{MediaSource, MediaSourceKind, ResolvedPost},
};

use super::REVIEWED_MEDIA_HOSTS;

pub(super) fn extract_universal_data(html: &str) -> Option<Value> {
    static SCRIPT_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = SCRIPT_RE.get_or_init(|| {
        Regex::new(
            r#"(?s)<script[^>]+id=["']__UNIVERSAL_DATA_FOR_REHYDRATION__["'][^>]*>(.*?)</script>"#,
        )
        .expect("constant TikTok universal data regex must compile")
    });
    let body = regex.captures(html)?.get(1)?.as_str().trim();
    let parsed: Value = serde_json::from_str(body).ok()?;
    parsed.get("__DEFAULT_SCOPE__").cloned()
}

pub(super) fn build_post_from_universal(aweme_id: &str, scope: &Value) -> Result<ResolvedPost> {
    let detail = scope
        .get("webapp.video-detail")
        .ok_or(Error::UpstreamChanged)?;
    let status = detail
        .get("statusCode")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .unwrap_or(0);
    let Some(item) = detail
        .pointer("/itemInfo/itemStruct")
        .filter(|v| v.is_object())
    else {
        return Err(match status {
            10216 | 10222 => Error::LoginRequired,
            10204 => Error::NotFound,
            _ => Error::UpstreamChanged,
        });
    };

    let title = item
        .get("desc")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let canonical_url = Url::parse(&format!("https://www.tiktok.com/@_/video/{aweme_id}"))
        .map_err(|_| Error::UpstreamChanged)?;

    // Photo slideshows carry `imagePost.images`.
    if let Some(images) = item
        .pointer("/imagePost/images")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
    {
        let mut sources = Vec::new();
        let mut seen = HashSet::new();
        for img in images {
            let url = img
                .pointer("/imageURL/urlList/0")
                .or_else(|| img.pointer("/image_url/url_list/0"))
                .and_then(Value::as_str)
                .and_then(parse_reviewed_https);
            if let Some(url) = url
                && seen.insert(url.clone())
            {
                let width = img
                    .get("imageWidth")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|v| *v > 0);
                let height = img
                    .get("imageHeight")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|v| *v > 0);
                sources.push(
                    MediaSource::new(url)
                        .with_provenance(MediaSourceKind::Direct)
                        .with_dimensions(width, height),
                );
            }
        }
        if !sources.is_empty() {
            let cover = sources.first().map(|s| s.url.clone());
            return ResolvedPost::new_image_set(
                PlatformId::Tiktok,
                aweme_id,
                canonical_url,
                title,
                cover,
                sources,
            );
        }
    }

    let video = item.get("video").ok_or(Error::MediaUnavailable)?;
    let cover_url = pick_cover(video);
    let duration = video
        .get("duration")
        .and_then(Value::as_u64)
        .filter(|s| *s > 0);
    let mut sources = collect_video_sources(video, duration, cover_url.as_ref());
    if sources.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let primary = sources.remove(0);
    Ok(ResolvedPost::new_video(
        PlatformId::Tiktok,
        aweme_id,
        canonical_url,
        title,
        cover_url,
        primary,
        sources,
    ))
}

pub(super) fn build_post_from_ytdlp(requested_url: &Url, info: YtDlpInfo) -> Result<ResolvedPost> {
    if info.is_live {
        return Err(Error::UnsupportedContent("不支援直播串流".into()));
    }
    let canonical_url = info.webpage_url.unwrap_or_else(|| requested_url.clone());
    let cover_url = info
        .thumbnail_url
        .filter(|url| is_reviewed_https_url(url, REVIEWED_MEDIA_HOSTS));
    let source = MediaSource::new(canonical_url.clone())
        .with_provenance(MediaSourceKind::External)
        .with_codec(info.codec)
        .with_dimensions(info.width, info.height)
        .with_size_hint(info.size_hint)
        .with_duration_secs(info.duration_secs)
        .with_thumb_url(cover_url.clone());
    let mut post = ResolvedPost::new_video(
        PlatformId::Tiktok,
        info.id,
        canonical_url,
        info.title,
        cover_url,
        source,
        Vec::new(),
    );
    post.content = info.description;
    Ok(post)
}

fn collect_video_sources(
    video: &Value,
    default_duration: Option<u64>,
    cover: Option<&Url>,
) -> Vec<MediaSource> {
    let mut candidates: Vec<((u64, u64, u64), MediaSource)> = Vec::new();
    let mut seen = HashSet::new();

    let default_w = video
        .get("width")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let default_h = video
        .get("height")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);

    if let Some(bitrates) = video
        .get("bitrateInfo")
        .or_else(|| video.get("bit_rate"))
        .and_then(Value::as_array)
    {
        for br in bitrates {
            let play = br
                .get("PlayAddr")
                .or_else(|| br.get("play_addr"))
                .unwrap_or(&Value::Null);
            let urls = extract_url_list(play);
            let width = play
                .get("Width")
                .or_else(|| play.get("width"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| *v > 0)
                .or(default_w);
            let height = play
                .get("Height")
                .or_else(|| play.get("height"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| *v > 0)
                .or(default_h);
            let bitrate = br
                .get("Bitrate")
                .or_else(|| br.get("bit_rate"))
                .and_then(Value::as_u64);
            let size = play
                .get("DataSize")
                .or_else(|| play.get("data_size"))
                .and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                });
            let rank = (
                u64::from(width.unwrap_or(0)) * u64::from(height.unwrap_or(0)),
                bitrate.unwrap_or(0),
                size.unwrap_or(0),
            );
            for url in urls {
                if seen.insert(url.clone()) {
                    candidates.push((
                        rank,
                        MediaSource::new(url)
                            .with_provenance(MediaSourceKind::Direct)
                            .with_dimensions(width, height)
                            .with_bitrate_bps(bitrate)
                            .with_size_hint(size)
                            .with_duration_secs(default_duration)
                            .with_thumb_url(cover.cloned()),
                    ));
                }
            }
        }
    }

    for key in ["playAddr", "play_addr", "downloadAddr", "download_addr"] {
        if let Some(node) = video.get(key) {
            for url in extract_url_list(node) {
                if seen.insert(url.clone()) {
                    candidates.push((
                        (
                            u64::from(default_w.unwrap_or(0)) * u64::from(default_h.unwrap_or(0)),
                            0,
                            0,
                        ),
                        MediaSource::new(url)
                            .with_provenance(MediaSourceKind::Direct)
                            .with_dimensions(default_w, default_h)
                            .with_duration_secs(default_duration)
                            .with_thumb_url(cover.cloned()),
                    ));
                }
            }
        }
    }

    candidates.sort_by_key(|a| std::cmp::Reverse(a.0));
    candidates.into_iter().map(|(_, src)| src).collect()
}

fn pick_cover(video: &Value) -> Option<Url> {
    for key in ["originCover", "origin_cover", "cover", "dynamicCover"] {
        if let Some(node) = video.get(key)
            && let Some(url) = extract_url_list(node).into_iter().next()
        {
            return Some(url);
        }
    }
    None
}

fn extract_url_list(value: &Value) -> Vec<Url> {
    let mut out = Vec::new();
    match value {
        Value::String(raw) => {
            if let Some(url) = parse_reviewed_https(raw) {
                out.push(url);
            }
        }
        Value::Array(items) => {
            for item in items {
                out.extend(extract_url_list(item));
            }
        }
        Value::Object(map) => {
            for key in ["UrlList", "urlList", "url_list"] {
                if let Some(list) = map.get(key) {
                    out.extend(extract_url_list(list));
                    break;
                }
            }
        }
        _ => {}
    }
    out
}

fn parse_reviewed_https(raw: &str) -> Option<Url> {
    let trimmed = raw.trim();
    let normalized = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_owned()
    };
    let mut url = Url::parse(&normalized).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS).then_some(url)
}
