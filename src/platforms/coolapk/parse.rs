//! Map Coolapk post HTML into normalized posts.

use std::sync::{Arc, LazyLock, Mutex};

use htmd::{
    HtmlToMarkdown,
    element_handler::{Element, HandlerResult, Handlers},
};
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost, VideoCodec},
    platforms::util::{
        MAX_HTML_DEPTH, MAX_HTML_NODES, ensure_html_bounded, normalize_markdown,
        normalize_whitespace,
    },
};

use super::hosts::REVIEWED_MEDIA_HOSTS;

const MAX_TITLE_FALLBACK_CHARS: usize = 80;
const MAX_IMAGE_URL_LEN: usize = 4096;
const MESSAGE_IMAGE_CLASS: &str = "message-image";
/// Rendition suffixes Coolapk appends to an original file name. The rendition
/// is much smaller than the original (the `.m.jpg` of a `@2160x3840.jpg`
/// measured 720×1280), so known suffixes are resolved back to the original.
const DERIVATIVE_SUFFIXES: [&str; 4] = [".m.jpg", ".s.jpg", ".m.webp", ".s.webp"];

static MESSAGE_TITLE_SELECTOR: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse(".message-title").expect("constant Coolapk selector"));
static FEED_ARTICLE_SELECTOR: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse(".feed-article-message").expect("constant Coolapk selector"));
static FEED_MESSAGE_SELECTOR: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse(".feed-message").expect("constant Coolapk selector"));
static IMAGE_GROUP_SELECTOR: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse(".message-image-group").expect("constant Coolapk selector"));
static IMG_SELECTOR: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("img").expect("constant Coolapk image selector"));

pub(super) fn build_post(
    html: &str,
    canonical_url: Url,
    post_id: String,
    has_access_params: bool,
) -> Result<ResolvedPost> {
    let document = Html::parse_document(html);

    // Article-style posts carry a title and a dedicated article body.
    if let Some(title) = element_text(&document, &MESSAGE_TITLE_SELECTOR) {
        let Some(container) = document.select(&FEED_ARTICLE_SELECTOR).next() else {
            return Err(missing_content_error(has_access_params));
        };
        let (content, images) = markdown_body(container, &canonical_url, true)?;
        return finish_post(canonical_url, post_id, Some(title), content, images);
    }

    // Short posts have a feed message and a separate image group.
    let feed = document.select(&FEED_MESSAGE_SELECTOR).next();
    let image_group = document.select(&IMAGE_GROUP_SELECTOR).next();
    if feed.is_none() && image_group.is_none() {
        return Err(missing_content_error(has_access_params));
    }

    let mut content = None;
    let mut images = Vec::new();
    let mut title = None;
    if let Some(feed) = feed {
        title = first_content_line(feed);
        let (feed_content, feed_images) = markdown_body(feed, &canonical_url, false)?;
        content = feed_content;
        images = feed_images;
    }
    if let Some(group) = image_group {
        let group_images = collect_images(group, &canonical_url);
        append_images(&mut content, &mut images, group_images);
    }

    finish_post(canonical_url, post_id, title, content, images)
}

fn missing_content_error(has_access_params: bool) -> Error {
    if has_access_params {
        Error::UpstreamChanged
    } else {
        Error::NotFound
    }
}

fn finish_post(
    canonical_url: Url,
    post_id: String,
    title: Option<String>,
    content: Option<String>,
    images: Vec<Url>,
) -> Result<ResolvedPost> {
    if images.is_empty() {
        return ResolvedPost::new_rich_text(
            PlatformId::Coolapk,
            post_id,
            canonical_url,
            title,
            None,
            content,
            Vec::new(),
        );
    }
    let cover_url = images.first().cloned();
    let has_gif = images
        .iter()
        .any(|url| url.path().to_ascii_lowercase().ends_with(".gif"));
    if has_gif {
        let items = images
            .into_iter()
            .map(|url| {
                let is_gif = url.path().to_ascii_lowercase().ends_with(".gif");
                let source = image_source(url);
                if is_gif {
                    MediaItem::Animation { source }
                } else {
                    MediaItem::Image { source }
                }
            })
            .collect();
        let post = ResolvedPost::new_mixed(
            PlatformId::Coolapk,
            post_id,
            canonical_url,
            title,
            cover_url,
            items,
        )?;
        return Ok(post.with_content(content));
    }
    let images = images.into_iter().map(image_source).collect::<Vec<_>>();
    let post = ResolvedPost::new_image_set(
        PlatformId::Coolapk,
        post_id,
        canonical_url,
        title,
        cover_url,
        images,
    )?;
    Ok(post.with_content(content))
}

fn element_text(document: &Html, selector: &Selector) -> Option<String> {
    document.select(selector).next().and_then(|element| {
        let text = element.text().collect::<String>();
        normalize_whitespace(&text)
    })
}

fn first_content_line(container: ElementRef<'_>) -> Option<String> {
    let text = container.text().collect::<Vec<_>>().join("\n");
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| {
            let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
            collapsed.chars().take(MAX_TITLE_FALLBACK_CHARS).collect()
        })
}

/// Converts a message body to Markdown and collects reviewed images in
/// document order. Images are emitted inline so the downloader can rewrite the
/// links to saved local files.
fn markdown_body(
    container: ElementRef<'_>,
    base_url: &Url,
    only_message_images: bool,
) -> Result<(Option<String>, Vec<Url>)> {
    ensure_html_bounded(*container, MAX_HTML_DEPTH, MAX_HTML_NODES)?;
    let images = Arc::new(Mutex::new(Vec::<Url>::new()));
    let handler_images = Arc::clone(&images);
    let base_url = base_url.clone();
    let converter = HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style"])
        .add_handler(
            vec!["img"],
            move |_handlers: &dyn Handlers, element: &Element<'_>| -> Option<HandlerResult> {
                if only_message_images && !has_message_image_class(element) {
                    return None;
                }
                let url = ["data-src", "src"].into_iter().find_map(|attribute| {
                    element
                        .node
                        .attr(attribute)
                        .as_deref()
                        .and_then(|raw| reviewed_media_url(raw, &base_url))
                })?;
                let mut images = handler_images.lock().ok()?;
                if images.iter().any(|existing| existing == &url) {
                    return None;
                }
                images.push(url.clone());
                Some(format!("![{}]({url})", crate::i18n::t("markdown.image_alt")).into())
            },
        )
        .build();

    let markdown = converter.convert(container.inner_html());
    let image_urls = images
        .lock()
        .map(|images| images.clone())
        .unwrap_or_default();
    let content = markdown
        .ok()
        .map(|markdown| normalize_markdown(&markdown))
        .filter(|content| !content.is_empty());
    Ok((content, image_urls))
}

fn has_message_image_class(element: &Element<'_>) -> bool {
    element.node.attr("class").is_some_and(|classes| {
        classes
            .split_whitespace()
            .any(|class| class == MESSAGE_IMAGE_CLASS)
    })
}

/// Collects images from the short-post image group in document order.
fn collect_images(container: ElementRef<'_>, base_url: &Url) -> Vec<Url> {
    let mut images = Vec::<Url>::new();
    for element in container.select(&IMG_SELECTOR) {
        let url = ["data-src", "src"].into_iter().find_map(|attribute| {
            element
                .value()
                .attr(attribute)
                .and_then(|raw| reviewed_media_url(raw, base_url))
        });
        let Some(url) = url else {
            continue;
        };
        if !images.iter().any(|existing| existing == &url) {
            images.push(url);
        }
    }
    images
}

/// Appends image links that are not already present in the body so the saved
/// Markdown references every downloaded image.
fn append_images(content: &mut Option<String>, images: &mut Vec<Url>, extra: Vec<Url>) {
    let mut suffix = String::new();
    for url in extra {
        if images.iter().any(|existing| existing == &url) {
            continue;
        }
        images.push(url.clone());
        if !suffix.is_empty() {
            suffix.push_str("\n\n");
        }
        suffix.push_str(&format!(
            "![{}]({url})",
            crate::i18n::t("markdown.image_alt")
        ));
    }
    if suffix.is_empty() {
        return;
    }
    *content = Some(match content.take() {
        Some(content) if !content.is_empty() => format!("{content}\n\n{suffix}"),
        _ => suffix,
    });
}

/// Resolves relative and protocol-relative media URLs against the post page,
/// upgrades plain HTTP, and checks the reviewed allowlist. Known derivative
/// renditions are mapped back to the original file. Only the host is logged;
/// full media URLs stay private.
fn reviewed_media_url(raw: &str, base: &Url) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_IMAGE_URL_LEN {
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
            tracing::debug!(host, "skipping unreviewed Coolapk media host");
        }
        return None;
    }
    // Pages reference downscaled renditions. Resolve them back to the
    // original for the Markdown link and the media source alike: the
    // downloader rewrites a link only when it equals the URL it downloaded.
    let path_len = url.path().len();
    let path = original_media_path(url.path());
    if path.len() != path_len {
        let path = path.to_owned();
        url.set_path(&path);
    }
    Some(url)
}

/// Returns the path of the original file behind a known derivative rendition
/// (see [`DERIVATIVE_SUFFIXES`]); any other path is returned unchanged.
pub(super) fn original_media_path(path: &str) -> &str {
    DERIVATIVE_SUFFIXES
        .iter()
        .find_map(|suffix| path.strip_suffix(suffix))
        .filter(|original| {
            original
                .rsplit('/')
                .next()
                .is_some_and(|name| !name.is_empty())
        })
        .unwrap_or(path)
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
