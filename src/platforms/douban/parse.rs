use std::collections::HashSet;

use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost},
    platforms::util::convert_html_bounded,
};

use super::REVIEWED_MEDIA_HOSTS;

pub(super) fn build_topic_post(topic_id: &str, data: &Value) -> Result<ResolvedPost> {
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let html_content = data
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let markdown = if html_content.trim().is_empty() {
        None
    } else {
        let converted = convert_html_bounded(html_content)?;
        let trimmed = converted.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    };

    let mut media = Vec::new();
    let mut seen = HashSet::new();

    if let Some(video_info) = data.get("video_info").filter(|v| v.is_object())
        && let Some(video_item) = parse_video_item(video_info)
        && seen.insert(video_item.sources()[0].url.clone())
    {
        media.push(video_item);
    }

    if let Some(photos) = data.get("photos").and_then(Value::as_array) {
        for photo in photos {
            if let Some(item) = parse_photo_item(photo)
                && seen.insert(item.sources()[0].url.clone())
            {
                media.push(item);
            }
        }
    }

    let canonical_url = Url::parse(&format!("https://www.douban.com/group/topic/{topic_id}/"))
        .map_err(|_| Error::UpstreamChanged)?;

    if media.is_empty() {
        return ResolvedPost::new_rich_text(
            PlatformId::Douban,
            topic_id,
            canonical_url,
            title,
            None,
            markdown,
            Vec::new(),
        );
    }

    let cover_url = media.iter().find_map(|item| match item {
        MediaItem::Image { source } | MediaItem::Animation { source } => Some(source.url.clone()),
        MediaItem::Video { primary, .. } => primary.thumb_url.clone(),
        MediaItem::LivePhoto { image, .. } => Some(image.url.clone()),
        MediaItem::Audio { .. } => None,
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
            PlatformId::Douban,
            topic_id,
            canonical_url,
            title,
            cover_url,
            images,
        )?
    } else if media.len() == 1 && matches!(media.first(), Some(MediaItem::Video { .. })) {
        let MediaItem::Video { primary, fallbacks } = media.remove(0) else {
            unreachable!("checked first item is MediaItem::Video");
        };
        ResolvedPost::new_video(
            PlatformId::Douban,
            topic_id,
            canonical_url,
            title,
            cover_url,
            primary,
            fallbacks,
        )
    } else {
        ResolvedPost::new_mixed(
            PlatformId::Douban,
            topic_id,
            canonical_url,
            title,
            cover_url,
            media,
        )?
    };
    post.content = markdown;
    Ok(post)
}

fn parse_video_item(video_info: &Value) -> Option<MediaItem> {
    let url = video_info
        .get("video_url")
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https)?;
    let thumb = video_info
        .get("cover_url")
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https);
    let width = video_info
        .get("video_width")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let height = video_info
        .get("video_height")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let duration = parse_duration_secs(video_info.get("duration"));
    let primary = MediaSource::new(url)
        .with_provenance(MediaSourceKind::Direct)
        .with_dimensions(width, height)
        .with_duration_secs(duration)
        .with_thumb_url(thumb);
    Some(MediaItem::Video {
        primary,
        fallbacks: Vec::new(),
    })
}

fn parse_photo_item(photo: &Value) -> Option<MediaItem> {
    let image = photo.get("image")?;
    let normal_url = image
        .pointer("/normal/url")
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https);

    if image.get("is_animated").and_then(Value::as_bool) == Some(true)
        && let Some(video) = image.get("video")
        && let Some(video_url) = video
            .get("url")
            .and_then(Value::as_str)
            .and_then(parse_reviewed_https)
    {
        let width = video
            .get("width")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        let height = video
            .get("height")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        return Some(MediaItem::Animation {
            source: MediaSource::new(video_url)
                .with_provenance(MediaSourceKind::Direct)
                .with_dimensions(width, height)
                .with_thumb_url(normal_url),
        });
    }

    let chosen = image
        .get("large")
        .filter(|v| v.get("url").and_then(Value::as_str).is_some())
        .or_else(|| image.get("normal"))?;
    let url = chosen
        .get("url")
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https)?;
    let width = chosen
        .get("width")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let height = chosen
        .get("height")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let thumb = normal_url.filter(|u| *u != url);
    Some(MediaItem::Image {
        source: MediaSource::new(url)
            .with_provenance(MediaSourceKind::Direct)
            .with_dimensions(width, height)
            .with_thumb_url(thumb),
    })
}

pub(super) fn parse_duration_secs(value: Option<&Value>) -> Option<u64> {
    let val = value?;
    if let Some(secs) = val.as_u64() {
        return (secs > 0).then_some(secs);
    }
    let text = val.as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    let mut total: u64 = 0;
    for part in text.split(':') {
        let num = part.parse::<u64>().ok()?;
        total = total.checked_mul(60)?.checked_add(num)?;
    }
    (total > 0).then_some(total)
}

fn parse_reviewed_https(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS).then_some(url)
}
