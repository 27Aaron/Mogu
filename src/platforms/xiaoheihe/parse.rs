use std::collections::HashSet;

use regex::Regex;
use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost},
    platforms::util::convert_html_bounded,
};

use super::REVIEWED_MEDIA_HOSTS;

pub(super) fn original_image_url(raw: &str) -> String {
    static THUMB_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = THUMB_RE
        .get_or_init(|| Regex::new(r"/thumb\.(\w+)$").expect("constant thumb regex must compile"));
    let base = raw.split('?').next().unwrap_or(raw);
    regex.replace(base, ".$1").into_owned()
}

pub(super) fn parse_link_tree(link_id: &str, result: &Value) -> Result<ResolvedPost> {
    let link = result.get("link").ok_or(Error::UpstreamChanged)?;
    let title = link
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let raw_text = link.get("text").and_then(Value::as_str).unwrap_or_default();
    let canonical_url = Url::parse(&format!("https://www.xiaoheihe.cn/app/bbs/link/{link_id}"))
        .map_err(|_| Error::UpstreamChanged)?;

    if link.get("has_video").and_then(Value::as_bool) == Some(true) {
        let video_url = link
            .get("video_url")
            .and_then(Value::as_str)
            .and_then(parse_reviewed_https)
            .ok_or(Error::MediaUnavailable)?;
        let thumb_url = link
            .get("video_thumb")
            .and_then(Value::as_str)
            .and_then(parse_reviewed_https);
        let source = MediaSource::new(video_url)
            .with_provenance(MediaSourceKind::Direct)
            .with_thumb_url(thumb_url.clone());
        let mut post = ResolvedPost::new_video(
            PlatformId::Xiaoheihe,
            link_id,
            canonical_url,
            title,
            thumb_url,
            source,
            Vec::new(),
        );
        let trimmed = raw_text.trim();
        if !trimmed.is_empty() {
            post.content = Some(trimmed.to_owned());
        }
        return Ok(post);
    }

    let blocks: Vec<Value> = serde_json::from_str(raw_text).map_err(|_| Error::UpstreamChanged)?;
    let mut content: Option<String> = None;
    let mut media: Vec<MediaItem> = Vec::new();
    let mut seen = HashSet::new();

    if let Some(first) = blocks.first() {
        let block_type = first.get("type").and_then(Value::as_str).unwrap_or("");
        let block_text = first.get("text").and_then(Value::as_str).unwrap_or("");
        if !block_text.trim().is_empty() {
            let rendered = if block_type == "html" {
                convert_html_bounded(block_text)?
            } else {
                block_text.to_owned()
            };
            let trimmed = rendered.trim();
            if !trimmed.is_empty() {
                content = Some(trimmed.to_owned());
            }
        }
    }

    for block in blocks.iter().skip(1) {
        if block.get("type").and_then(Value::as_str) != Some("img") {
            continue;
        }
        let Some(raw_img) = block.get("url").and_then(Value::as_str) else {
            continue;
        };
        let orig = original_image_url(raw_img);
        let Some(url) = parse_reviewed_https(&orig) else {
            continue;
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        let thumb = parse_reviewed_https(raw_img).filter(|u| *u != url);
        let width = parse_dim(block.get("width"));
        let height = parse_dim(block.get("height"));
        let source = MediaSource::new(url)
            .with_provenance(MediaSourceKind::Direct)
            .with_dimensions(width, height)
            .with_thumb_url(thumb);
        if orig.to_ascii_lowercase().contains(".gif") {
            media.push(MediaItem::Animation { source });
        } else {
            media.push(MediaItem::Image { source });
        }
    }

    if media.is_empty() {
        return ResolvedPost::new_rich_text(
            PlatformId::Xiaoheihe,
            link_id,
            canonical_url,
            title,
            None,
            content,
            Vec::new(),
        );
    }

    let cover_url = media.iter().find_map(|item| match item {
        MediaItem::Image { source } | MediaItem::Animation { source } => Some(source.url.clone()),
        _ => None,
    });
    let all_images = media
        .iter()
        .all(|item| matches!(item, MediaItem::Image { .. }));
    let mut post = if all_images {
        let images = media
            .into_iter()
            .filter_map(|item| match item {
                MediaItem::Image { source } => Some(source),
                _ => None,
            })
            .collect();
        ResolvedPost::new_image_set(
            PlatformId::Xiaoheihe,
            link_id,
            canonical_url,
            title,
            cover_url,
            images,
        )?
    } else {
        ResolvedPost::new_mixed(
            PlatformId::Xiaoheihe,
            link_id,
            canonical_url,
            title,
            cover_url,
            media,
        )?
    };
    post.content = content;
    Ok(post)
}

fn parse_dim(value: Option<&Value>) -> Option<u32> {
    let val = value?;
    if let Some(n) = val.as_u64() {
        return u32::try_from(n).ok().filter(|v| *v > 0);
    }
    if let Some(f) = val.as_f64() {
        return float_to_positive_u32(f);
    }
    val.as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .and_then(float_to_positive_u32)
}

fn float_to_positive_u32(f: f64) -> Option<u32> {
    if !f.is_finite() || f <= 0.0 || f > f64::from(u32::MAX) {
        return None;
    }
    let rounded = f.round();
    (rounded >= 1.0 && rounded <= f64::from(u32::MAX)).then_some(rounded as u32)
}

fn parse_reviewed_https(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS).then_some(url)
}
