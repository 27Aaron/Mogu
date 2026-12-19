use std::collections::HashSet;

use regex::Regex;
use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::{YtDlpInfo, host::is_reviewed_https_url},
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost},
};

use super::REVIEWED_MEDIA_HOSTS;

fn is_valid_shortcode(candidate: &str) -> bool {
    !candidate.is_empty()
        && candidate.len() <= 64
        && candidate
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub(super) fn parse_v1_post(shortcode: &str, item: &Value) -> Result<ResolvedPost> {
    let code = item
        .get("code")
        .or_else(|| item.get("shortcode"))
        .and_then(Value::as_str)
        .filter(|s| is_valid_shortcode(s))
        .unwrap_or(shortcode);
    let caption = extract_caption(item.get("caption"));
    let title = item
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| first_line(caption.as_deref()));

    let mut items = Vec::new();
    let mut seen = HashSet::new();
    match item.get("media_type").and_then(Value::as_u64) {
        Some(8) => {
            let carousel = item
                .get("carousel_media")
                .and_then(Value::as_array)
                .ok_or(Error::MediaUnavailable)?;
            for entry in carousel {
                if let Some(m) = parse_v1_media_item(entry)
                    && seen.insert(m.sources()[0].url.clone())
                {
                    items.push(m);
                }
            }
        }
        Some(1 | 2) => {
            if let Some(m) = parse_v1_media_item(item) {
                items.push(m);
            }
        }
        _ => return Err(Error::UpstreamChanged),
    }

    build_post(code, title, caption, items)
}

pub(super) fn parse_graph_node(shortcode: &str, node: &Value) -> Result<ResolvedPost> {
    let code = node
        .get("shortcode")
        .or_else(|| node.get("code"))
        .and_then(Value::as_str)
        .filter(|s| is_valid_shortcode(s))
        .unwrap_or(shortcode);
    let caption = node
        .pointer("/edge_media_to_caption/edges/0/node/text")
        .and_then(Value::as_str)
        .or_else(|| node.get("caption").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let title = node
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| first_line(caption.as_deref()));

    let mut items = Vec::new();
    let mut seen = HashSet::new();
    match node.get("__typename").and_then(Value::as_str) {
        Some("GraphSidecar") => {
            let edges = node
                .pointer("/edge_sidecar_to_children/edges")
                .and_then(Value::as_array)
                .ok_or(Error::MediaUnavailable)?;
            for edge in edges {
                if let Some(child) = edge.get("node")
                    && let Some(m) = parse_graph_media_item(child)
                    && seen.insert(m.sources()[0].url.clone())
                {
                    items.push(m);
                }
            }
        }
        Some("GraphImage" | "GraphVideo") => {
            if let Some(m) = parse_graph_media_item(node) {
                items.push(m);
            }
        }
        _ => return Err(Error::UpstreamChanged),
    }

    build_post(code, title, caption, items)
}

pub(super) fn extract_embed_shortcode_media(html: &str) -> Option<Value> {
    static INIT_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = INIT_RE.get_or_init(|| {
        Regex::new(r#"(?s)"init",\[\],\[(.*?)\]\],"#).expect("constant IG embed regex")
    });
    let inner = regex.captures(html)?.get(1)?.as_str();
    let arr: Value = serde_json::from_str(&format!("[{inner}]")).ok()?;
    let ctx_val = arr.get(0)?.get("contextJSON")?;
    let ctx: Value = match ctx_val {
        Value::String(s) => serde_json::from_str(s).ok()?,
        other => other.clone(),
    };
    ctx.pointer("/gql_data/shortcode_media")
        .filter(|v| v.is_object())
        .cloned()
}

pub(super) fn build_post_from_ytdlp(shortcode: &str, info: YtDlpInfo) -> Result<ResolvedPost> {
    if info.is_live {
        return Err(Error::UnsupportedContent(
            crate::i18n::t("media.ytdlp.live_unsupported").into(),
        ));
    }
    let canonical_url = Url::parse(&format!("https://www.instagram.com/p/{shortcode}/"))
        .map_err(|_| Error::UpstreamChanged)?;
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
        PlatformId::Instagram,
        shortcode,
        canonical_url,
        info.title,
        cover_url,
        source,
        Vec::new(),
    );
    post.content = info.description;
    Ok(post)
}

fn parse_v1_media_item(item: &Value) -> Option<MediaItem> {
    let display = item
        .pointer("/image_versions2/candidates/0/url")
        .or_else(|| item.get("display_url"))
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https);
    let width = item
        .get("original_width")
        .or_else(|| item.pointer("/image_versions2/candidates/0/width"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let height = item
        .get("original_height")
        .or_else(|| item.pointer("/image_versions2/candidates/0/height"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let duration = item
        .get("video_duration")
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0)
        .map(|s| s.round() as u64);

    if let Some(videos) = item.get("video_versions").and_then(Value::as_array) {
        let mut sources = Vec::new();
        let mut seen = HashSet::new();
        for v in videos {
            if let Some(url) = v
                .get("url")
                .and_then(Value::as_str)
                .and_then(parse_reviewed_https)
                && seen.insert(url.clone())
            {
                sources.push(
                    MediaSource::new(url)
                        .with_provenance(MediaSourceKind::Direct)
                        .with_dimensions(width, height)
                        .with_duration_secs(duration)
                        .with_thumb_url(display.clone()),
                );
            }
        }
        if !sources.is_empty() {
            let primary = sources.remove(0);
            return Some(MediaItem::Video {
                primary,
                fallbacks: sources,
            });
        }
    }

    display.map(|url| MediaItem::Image {
        source: MediaSource::new(url)
            .with_provenance(MediaSourceKind::Direct)
            .with_dimensions(width, height),
    })
}

fn parse_graph_media_item(node: &Value) -> Option<MediaItem> {
    let display = node
        .get("display_url")
        .or_else(|| node.get("display_src"))
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https);
    let width = node
        .pointer("/dimensions/width")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let height = node
        .pointer("/dimensions/height")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let duration = node
        .get("video_duration")
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0)
        .map(|s| s.round() as u64);

    if let Some(video_url) = node
        .get("video_url")
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https)
    {
        return Some(MediaItem::Video {
            primary: MediaSource::new(video_url)
                .with_provenance(MediaSourceKind::Direct)
                .with_dimensions(width, height)
                .with_duration_secs(duration)
                .with_thumb_url(display),
            fallbacks: Vec::new(),
        });
    }

    display.map(|url| MediaItem::Image {
        source: MediaSource::new(url)
            .with_provenance(MediaSourceKind::Direct)
            .with_dimensions(width, height),
    })
}

fn build_post(
    shortcode: &str,
    title: Option<String>,
    caption: Option<String>,
    mut items: Vec<MediaItem>,
) -> Result<ResolvedPost> {
    if items.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let canonical_url = Url::parse(&format!("https://www.instagram.com/p/{shortcode}/"))
        .map_err(|_| Error::UpstreamChanged)?;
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
            PlatformId::Instagram,
            shortcode,
            canonical_url,
            title,
            cover_url,
            images,
        )?
    } else if items.len() == 1 && matches!(items.first(), Some(MediaItem::Video { .. })) {
        let MediaItem::Video { primary, fallbacks } = items.remove(0) else {
            unreachable!("checked first item is MediaItem::Video");
        };
        ResolvedPost::new_video(
            PlatformId::Instagram,
            shortcode,
            canonical_url,
            title,
            cover_url,
            primary,
            fallbacks,
        )
    } else {
        ResolvedPost::new_mixed(
            PlatformId::Instagram,
            shortcode,
            canonical_url,
            title,
            cover_url,
            items,
        )?
    };
    post.content = caption;
    Ok(post)
}

fn extract_caption(value: Option<&Value>) -> Option<String> {
    let val = value?;
    let raw = val
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| val.as_str())?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn first_line(text: Option<&str>) -> Option<String> {
    text?
        .lines()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_reviewed_https(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS).then_some(url)
}
