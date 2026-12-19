use std::collections::HashSet;

use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost},
};

use super::REVIEWED_MEDIA_HOSTS;

pub(super) fn parse_graphql_post(
    canonical_url: &Url,
    shortcode: &str,
    payload: &Value,
) -> Result<ResolvedPost> {
    if payload
        .get("errors")
        .and_then(Value::as_array)
        .is_some_and(|e| !e.is_empty())
    {
        return Err(Error::UpstreamChanged);
    }

    let post_node = extract_post_node(payload, shortcode).ok_or(Error::NotFound)?;
    let caption = post_node
        .get("caption")
        .and_then(|v| v.get("text").and_then(Value::as_str).or_else(|| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut items = Vec::new();
    let mut seen = HashSet::new();
    match post_node.get("media_type").and_then(Value::as_u64) {
        Some(1) => {
            if let Some(item) = parse_image_node(post_node)
                && seen.insert(item.sources()[0].url.clone())
            {
                items.push(item);
            }
        }
        Some(2) => {
            if let Some(item) = parse_video_node(post_node)
                && seen.insert(item.sources()[0].url.clone())
            {
                items.push(item);
            }
        }
        Some(8) => {
            if let Some(carousel) = post_node.get("carousel_media").and_then(Value::as_array) {
                for entry in carousel {
                    let parsed = if entry
                        .get("video_versions")
                        .and_then(Value::as_array)
                        .is_some_and(|v| !v.is_empty())
                    {
                        parse_video_node(entry)
                    } else {
                        parse_image_node(entry)
                    };
                    if let Some(item) = parsed
                        && seen.insert(item.sources()[0].url.clone())
                    {
                        items.push(item);
                    }
                }
            }
        }
        _ => {}
    }

    let title = caption.as_deref().and_then(|text| {
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
    });

    if items.is_empty() {
        return ResolvedPost::new_text(
            PlatformId::Threads,
            shortcode,
            canonical_url.clone(),
            title,
            caption,
        );
    }

    let cover_url = items.iter().find_map(|item| match item {
        MediaItem::Image { source } | MediaItem::Animation { source } => Some(source.url.clone()),
        MediaItem::Video { primary, .. } => primary.thumb_url.clone(),
        MediaItem::LivePhoto { image, .. } => Some(image.url.clone()),
        MediaItem::Audio { .. } => None,
    });

    let all_images = items
        .iter()
        .all(|item| matches!(item, MediaItem::Image { .. }));
    let mut post = if all_images {
        let images = items
            .into_iter()
            .filter_map(|item| match item {
                MediaItem::Image { source } => Some(source),
                _ => None,
            })
            .collect();
        ResolvedPost::new_image_set(
            PlatformId::Threads,
            shortcode,
            canonical_url.clone(),
            title,
            cover_url,
            images,
        )?
    } else if items.len() == 1 && matches!(items.first(), Some(MediaItem::Video { .. })) {
        let MediaItem::Video { primary, fallbacks } = items.remove(0) else {
            unreachable!("checked first item is MediaItem::Video");
        };
        ResolvedPost::new_video(
            PlatformId::Threads,
            shortcode,
            canonical_url.clone(),
            title,
            cover_url,
            primary,
            fallbacks,
        )
    } else {
        ResolvedPost::new_mixed(
            PlatformId::Threads,
            shortcode,
            canonical_url.clone(),
            title,
            cover_url,
            items,
        )?
    };
    post.content = caption;
    Ok(post)
}

fn extract_post_node<'a>(payload: &'a Value, shortcode: &str) -> Option<&'a Value> {
    let edges = payload
        .pointer("/data/data/edges")
        .and_then(Value::as_array)?;
    let mut fallback: Option<&Value> = None;
    for edge in edges {
        let Some(thread_items) = edge.pointer("/node/thread_items").and_then(Value::as_array)
        else {
            continue;
        };
        for item in thread_items {
            let Some(post) = item.get("post").filter(|v| v.is_object()) else {
                continue;
            };
            if fallback.is_none() {
                fallback = Some(post);
            }
            if post.get("code").and_then(Value::as_str) == Some(shortcode) {
                return Some(post);
            }
        }
    }
    fallback
}

fn parse_image_node(node: &Value) -> Option<MediaItem> {
    let candidate = node.pointer("/image_versions2/candidates/0")?;
    let url = candidate
        .get("url")
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https)?;
    let width = candidate
        .get("width")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let height = candidate
        .get("height")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    Some(MediaItem::Image {
        source: MediaSource::new(url)
            .with_provenance(MediaSourceKind::Direct)
            .with_dimensions(width, height),
    })
}

fn parse_video_node(node: &Value) -> Option<MediaItem> {
    let videos = node.get("video_versions").and_then(Value::as_array)?;
    let thumb = node
        .pointer("/image_versions2/candidates/0/url")
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https);
    let width = node
        .get("original_width")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let height = node
        .get("original_height")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    for entry in videos {
        if let Some(url) = entry
            .get("url")
            .and_then(Value::as_str)
            .and_then(parse_reviewed_https)
            && seen.insert(url.clone())
        {
            sources.push(
                MediaSource::new(url)
                    .with_provenance(MediaSourceKind::Direct)
                    .with_dimensions(width, height)
                    .with_thumb_url(thumb.clone()),
            );
        }
    }
    if sources.is_empty() {
        return None;
    }
    let primary = sources.remove(0);
    Some(MediaItem::Video {
        primary,
        fallbacks: sources,
    })
}

fn parse_reviewed_https(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS).then_some(url)
}
