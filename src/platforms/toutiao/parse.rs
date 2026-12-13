//! Map Toutiao API payloads into normalized posts.

use ego_tree::NodeId;
use htmd::{
    HtmlToMarkdown,
    element_handler::{Element, HandlerResult, Handlers},
};
use scraper::{ElementRef, Html, Node};
use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost, VideoCodec},
};

use super::{hosts::REVIEWED_MEDIA_HOSTS, share::ContentHint, vod::PlayInfo};

const MAX_MEDIA_URL_LEN: usize = 4096;
const VIDEO_BOX_CLASS: &str = "tt-video-box";

pub(super) enum MediaDescriptor {
    Image {
        url: Url,
        width: Option<u32>,
        height: Option<u32>,
    },
    Video {
        token: String,
    },
}

pub(super) fn article_descriptors(
    html: &str,
    base: &Url,
) -> Result<(Vec<MediaDescriptor>, Option<String>)> {
    let document = Html::parse_fragment(html);
    let mut descriptors = Vec::new();
    walk_children(document.root_element(), base, &mut descriptors);

    let mut document = document;
    let mut video_boxes = Vec::new();
    collect_video_box_ids(document.tree.root(), &mut video_boxes);
    for id in video_boxes {
        if let Some(mut node) = document.tree.get_mut(id) {
            node.detach();
        }
    }
    let cleaned = document.root_element().inner_html();

    let base = base.clone();
    let converter = HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style"])
        .add_handler(
            vec!["img"],
            move |_handlers: &dyn Handlers, element: &Element<'_>| -> Option<HandlerResult> {
                let raw = element.node.attr("src");
                let url = reviewed_media_url(raw.as_deref()?, &base)?;
                Some(format!("![图片]({url})").into())
            },
        )
        .build();
    let content = converter
        .convert(cleaned)
        .ok()
        .map(|markdown| normalize_markdown(&markdown))
        .filter(|content| !content.is_empty());
    Ok((descriptors, content))
}

pub(super) fn build_micro_post(data: &Value, post_id: String) -> Result<ResolvedPost> {
    let thread = data.get("thread").ok_or(Error::UpstreamChanged)?;
    let base = thread.get("thread_base").ok_or(Error::UpstreamChanged)?;
    let content = base
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|content| !content.is_empty());
    let title = content.and_then(first_non_empty_line);
    let images = base
        .get("large_image_list")
        .and_then(Value::as_array)
        .ok_or(Error::UpstreamChanged)?;
    let canonical_url = ContentHint::Micro.canonical_url(&post_id);
    let mut sources = Vec::new();
    for image in images {
        let Some(raw) = image.get("url").and_then(Value::as_str) else {
            return Err(Error::UpstreamChanged);
        };
        let Some(url) = reviewed_media_url(raw, &canonical_url) else {
            continue;
        };
        sources.push(image_source(
            url,
            dimension(image, "width"),
            dimension(image, "height"),
        ));
    }
    if sources.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let content_with_images = append_image_links(content, &sources);
    let cover_url = sources.first().map(|source| source.url.clone());
    let post = ResolvedPost::new_image_set(
        PlatformId::Toutiao,
        post_id,
        canonical_url,
        title,
        cover_url,
        sources,
    )?;
    Ok(post.with_content(content_with_images))
}

pub(super) fn build_video_post(
    data: &Value,
    play_info: &PlayInfo,
    post_id: String,
) -> Result<ResolvedPost> {
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .and_then(normalize_whitespace);
    let canonical_url = ContentHint::Video.canonical_url(&post_id);
    let cover_url = data
        .get("poster_url")
        .and_then(Value::as_str)
        .and_then(|raw| reviewed_media_url(raw, &canonical_url));
    Ok(ResolvedPost::new_video(
        PlatformId::Toutiao,
        post_id,
        canonical_url,
        title,
        cover_url,
        video_source(play_info),
        Vec::new(),
    ))
}

pub(super) fn build_article_post(
    data: &Value,
    media: Vec<MediaItem>,
    content: Option<String>,
    post_id: String,
) -> Result<ResolvedPost> {
    if media.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .and_then(normalize_whitespace);
    let canonical_url = ContentHint::Article.canonical_url(&post_id);
    let cover_url = media.iter().find_map(item_cover).or_else(|| {
        data.get("poster_url")
            .and_then(Value::as_str)
            .and_then(|raw| reviewed_media_url(raw, &canonical_url))
    });
    finish_post(
        PlatformId::Toutiao,
        post_id,
        canonical_url,
        title,
        content,
        cover_url,
        media,
    )
}

pub(super) fn image_item(url: Url, width: Option<u32>, height: Option<u32>) -> MediaItem {
    MediaItem::Image {
        source: image_source(url, width, height),
    }
}

pub(super) fn video_item(play_info: &PlayInfo) -> MediaItem {
    MediaItem::Video {
        primary: video_source(play_info),
        fallbacks: Vec::new(),
    }
}

fn append_image_links(content: Option<&str>, sources: &[MediaSource]) -> Option<String> {
    let links = sources
        .iter()
        .map(|source| format!("![图片]({})", source.url))
        .collect::<Vec<_>>()
        .join("\n\n");
    if links.is_empty() {
        return content.map(str::to_owned);
    }
    Some(match content {
        Some(content) if !content.is_empty() => format!("{content}\n\n{links}"),
        _ => links,
    })
}

fn finish_post(
    platform: PlatformId,
    post_id: String,
    canonical_url: Url,
    title: Option<String>,
    content: Option<String>,
    cover_url: Option<Url>,
    media: Vec<MediaItem>,
) -> Result<ResolvedPost> {
    let has_video = media
        .iter()
        .any(|item| matches!(item, MediaItem::Video { .. }));
    let has_image = media
        .iter()
        .any(|item| matches!(item, MediaItem::Image { .. }));
    let post = match (has_video, has_image) {
        (true, true) => {
            ResolvedPost::new_mixed(platform, post_id, canonical_url, title, cover_url, media)?
        }
        (true, false) => {
            let mut sources = media
                .into_iter()
                .filter_map(|item| match item {
                    MediaItem::Video { primary, .. } => Some(primary),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let primary = sources.remove(0);
            ResolvedPost::new_video(
                platform,
                post_id,
                canonical_url,
                title,
                cover_url,
                primary,
                sources,
            )
        }
        (false, true) => {
            let sources = media
                .into_iter()
                .filter_map(|item| match item {
                    MediaItem::Image { source } => Some(source),
                    _ => None,
                })
                .collect::<Vec<_>>();
            ResolvedPost::new_image_set(
                platform,
                post_id,
                canonical_url,
                title,
                cover_url,
                sources,
            )?
        }
        (false, false) => return Err(Error::MediaUnavailable),
    };
    Ok(post.with_content(content))
}

fn walk_children(element: ElementRef<'_>, base: &Url, out: &mut Vec<MediaDescriptor>) {
    for child in element.children().filter_map(ElementRef::wrap) {
        if is_video_box(child) {
            if let Some(token) = child
                .value()
                .attr("data-token")
                .filter(|token| !token.is_empty())
            {
                out.push(MediaDescriptor::Video {
                    token: token.to_owned(),
                });
            }
            continue;
        }
        if child.value().name() == "img" {
            if let Some(raw) = child.value().attr("src")
                && let Some(url) = reviewed_media_url(raw, base)
            {
                out.push(MediaDescriptor::Image {
                    url,
                    width: attribute_dimension(child, "width"),
                    height: attribute_dimension(child, "height"),
                });
            }
            continue;
        }
        walk_children(child, base, out);
    }
}

fn is_video_box(element: ElementRef<'_>) -> bool {
    element.value().name() == "div"
        && element.value().attr("class").is_some_and(|classes| {
            classes
                .split_whitespace()
                .any(|class| class == VIDEO_BOX_CLASS)
        })
}

fn collect_video_box_ids(node: ego_tree::NodeRef<'_, Node>, ids: &mut Vec<NodeId>) {
    if let Node::Element(element) = node.value()
        && element.attr("class").is_some_and(|classes| {
            classes
                .split_whitespace()
                .any(|class| class == VIDEO_BOX_CLASS)
        })
    {
        ids.push(node.id());
        return;
    }
    for child in node.children() {
        collect_video_box_ids(child, ids);
    }
}

fn attribute_dimension(element: ElementRef<'_>, name: &str) -> Option<u32> {
    element
        .value()
        .attr(name)
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)
}

fn dimension(value: &Value, key: &str) -> Option<u32> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
}

fn item_cover(item: &MediaItem) -> Option<Url> {
    match item {
        MediaItem::Image { source } => Some(source.url.clone()),
        MediaItem::Video { .. } | MediaItem::Audio { .. } => None,
    }
}

fn video_source(play_info: &PlayInfo) -> MediaSource {
    MediaSource {
        url: play_info.url.clone(),
        codec: VideoCodec::Unknown,
        provenance: MediaSourceKind::Direct,
        width: play_info.width,
        height: play_info.height,
        size_hint: play_info.size,
        decode_key: None,
        label: None,
        bitrate_bps: None,
    }
}

fn image_source(url: Url, width: Option<u32>, height: Option<u32>) -> MediaSource {
    MediaSource {
        url,
        codec: VideoCodec::Unknown,
        provenance: MediaSourceKind::Direct,
        width,
        height,
        size_hint: None,
        decode_key: None,
        label: None,
        bitrate_bps: None,
    }
}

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
            tracing::debug!(host, "skipping unreviewed Toutiao media host");
        }
        return None;
    }
    Some(url)
}

fn normalize_markdown(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len());
    let mut blank_lines = 0;
    for line in raw.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank_lines += 1;
            if blank_lines > 1 {
                continue;
            }
        } else {
            blank_lines = 0;
        }
        if !normalized.is_empty() {
            normalized.push('\n');
        }
        normalized.push_str(line);
    }
    normalized.trim().to_owned()
}

fn first_non_empty_line(raw: &str) -> Option<String> {
    raw.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn normalize_whitespace(raw: &str) -> Option<String> {
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!normalized.is_empty()).then_some(normalized)
}
