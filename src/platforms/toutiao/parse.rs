//! Map Toutiao API payloads into normalized posts.

use ego_tree::{NodeId, NodeRef};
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
    platforms::util::{normalize_markdown, normalize_whitespace},
};

use super::{hosts::REVIEWED_MEDIA_HOSTS, nesting, share::ContentHint, vod::PlayInfo};

const MAX_MEDIA_URL_LEN: usize = 4096;
const VIDEO_BOX_CLASS: &str = "tt-video-box";
/// Deepest node an article may have. The Markdown converter recurses once per
/// level and measured at roughly 4-8 KiB of stack per level in a release build
/// for heavy elements such as nested tables (twice that in debug builds), so
/// this stays well below what tokio's default 2 MiB worker thread can hold and
/// far above what real articles need.
const MAX_ARTICLE_DEPTH: usize = 64;
/// Most nodes an article may have; real articles stay far below this.
const MAX_ARTICLE_NODES: usize = 200_000;
/// Nesting at which the raw markup is rejected before parsing. The parser is
/// iterative but its cost grows with the depth squared, so this bound only has
/// to be generous enough to never reject a real article.
const MAX_SCAN_DEPTH: usize = 2048;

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
    // Article markup is upstream content and may nest arbitrarily deep. Bound
    // it before the parser, which is iterative but slows down with the depth
    // squared, and again before the tree reaches anything recursive.
    if nesting::exceeds(html, MAX_SCAN_DEPTH) {
        return Err(Error::UpstreamChanged);
    }
    let document = Html::parse_fragment(html);
    ensure_bounded(&document, MAX_ARTICLE_DEPTH, MAX_ARTICLE_NODES)?;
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
                Some(format!("![圖片]({url})").into())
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

/// Rejects markup that nests too deep or is too large. The check uses an
/// explicit stack because it must survive exactly the input it rejects.
fn ensure_bounded(document: &Html, max_depth: usize, max_nodes: usize) -> Result<()> {
    let mut pending = vec![(document.tree.root(), 0usize)];
    let mut nodes = 0usize;
    while let Some((node, depth)) = pending.pop() {
        nodes += 1;
        if depth > max_depth || nodes > max_nodes {
            return Err(Error::UpstreamChanged);
        }
        for child in node.children() {
            pending.push((child, depth + 1));
        }
    }
    Ok(())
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
        play_info.fallbacks.clone(),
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
        fallbacks: play_info.fallbacks.clone(),
    }
}

fn append_image_links(content: Option<&str>, sources: &[MediaSource]) -> Option<String> {
    let links = sources
        .iter()
        .map(|source| format!("![圖片]({})", source.url))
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
    let video_count = media
        .iter()
        .filter(|item| matches!(item, MediaItem::Video { .. }))
        .count();
    let post = match (has_video, has_image) {
        (true, true) => {
            ResolvedPost::new_mixed(platform, post_id, canonical_url, title, cover_url, media)?
        }
        // Each video item is a distinct embed, not a quality variant of the
        // first one, so they stay independent with their own fallbacks.
        (true, false) if video_count > 1 => {
            ResolvedPost::new_mixed(platform, post_id, canonical_url, title, cover_url, media)?
        }
        (true, false) => {
            let (primary, fallbacks) = media
                .into_iter()
                .find_map(|item| match item {
                    MediaItem::Video { primary, fallbacks } => Some((primary, fallbacks)),
                    _ => None,
                })
                .ok_or(Error::MediaUnavailable)?;
            ResolvedPost::new_video(
                platform,
                post_id,
                canonical_url,
                title,
                cover_url,
                primary,
                fallbacks,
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

/// Collects media descriptors in document order. Article markup is upstream
/// content, so this walks with an explicit stack instead of recursing.
fn walk_children(root: ElementRef<'_>, base: &Url, out: &mut Vec<MediaDescriptor>) {
    // Children are pushed in reverse so that popping visits them left to
    // right, which keeps the descriptors in document order.
    let mut pending = element_children(root).rev().collect::<Vec<_>>();
    while let Some(child) = pending.pop() {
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
        pending.extend(element_children(child).rev());
    }
}

fn element_children(element: ElementRef<'_>) -> impl DoubleEndedIterator<Item = ElementRef<'_>> {
    element.children().filter_map(ElementRef::wrap)
}

fn is_video_box(element: ElementRef<'_>) -> bool {
    element.value().name() == "div"
        && element.value().attr("class").is_some_and(|classes| {
            classes
                .split_whitespace()
                .any(|class| class == VIDEO_BOX_CLASS)
        })
}

fn collect_video_box_ids(root: NodeRef<'_, Node>, ids: &mut Vec<NodeId>) {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if let Node::Element(element) = node.value()
            && element.attr("class").is_some_and(|classes| {
                classes
                    .split_whitespace()
                    .any(|class| class == VIDEO_BOX_CLASS)
            })
        {
            ids.push(node.id());
            continue;
        }
        pending.extend(node.children().rev());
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

fn first_non_empty_line(raw: &str) -> Option<String> {
    raw.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_check_is_exact_and_survives_its_own_input() {
        // Document(0) > html(1) > div(2) > p(3) > text(4); eight nodes in all.
        let document = Html::parse_fragment("<div><p>x</p></div><div><p>y</p></div>");
        assert!(ensure_bounded(&document, 4, 8).is_ok());
        assert!(matches!(
            ensure_bounded(&document, 3, 100),
            Err(Error::UpstreamChanged)
        ));
        assert!(matches!(
            ensure_bounded(&document, 100, 7),
            Err(Error::UpstreamChanged)
        ));

        // The check must not recurse: this depth overflowed the old walkers.
        let deep = Html::parse_fragment(&"<span>".repeat(70_000));
        assert!(matches!(
            ensure_bounded(&deep, MAX_ARTICLE_DEPTH, MAX_ARTICLE_NODES),
            Err(Error::UpstreamChanged)
        ));
    }
}
