//! Map Jandan post HTML into normalized posts.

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

pub(super) fn build_post(html: &str, canonical_url: Url, post_id: String) -> Result<ResolvedPost> {
    let document = Html::parse_document(html);
    let container = find_content_container(&document).ok_or(Error::UpstreamChanged)?;

    let title = article_title(&document, container);
    let (content, image_urls) = article_body(container, &canonical_url)?;
    if image_urls.is_empty() {
        return ResolvedPost::new_rich_text(
            PlatformId::Jandan,
            post_id,
            canonical_url,
            title,
            None,
            content,
            Vec::new(),
        );
    }

    let cover_url = image_urls.first().cloned();
    let has_gif = image_urls
        .iter()
        .any(|url| url.path().to_ascii_lowercase().ends_with(".gif"));
    if has_gif {
        let items = image_urls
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
            PlatformId::Jandan,
            post_id,
            canonical_url,
            title,
            cover_url,
            items,
        )?;
        return Ok(post.with_content(content));
    }
    let images = image_urls.into_iter().map(image_source).collect::<Vec<_>>();
    let post = ResolvedPost::new_image_set(
        PlatformId::Jandan,
        post_id,
        canonical_url,
        title,
        cover_url,
        images,
    )?;
    Ok(post.with_content(content))
}

static POST_CONTENT_SELECTOR: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse(".post-content").expect("constant content selector"));
static HEADING_SELECTOR: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("h1").expect("constant heading selector"));

fn find_content_container(document: &Html) -> Option<ElementRef<'_>> {
    document.select(&POST_CONTENT_SELECTOR).next()
}

fn article_title(document: &Html, container: ElementRef<'_>) -> Option<String> {
    let heading = document
        .select(&HEADING_SELECTOR)
        .next()
        .and_then(|element| {
            let text = element.text().collect::<String>();
            normalize_whitespace(&text)
        });

    match heading {
        Some(heading) if !is_post_number(&heading) => Some(heading),
        Some(heading) => first_content_line(container).or(Some(heading)),
        None => first_content_line(container),
    }
}

/// Topic posts use `No.<id>` as the visible heading, which is not a title.
fn is_post_number(title: &str) -> bool {
    let Some(rest) = title.strip_prefix("No.") else {
        return false;
    };
    let rest = rest.trim_start();
    !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit())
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

/// Converts the post body to Markdown and collects reviewed images in document
/// order. Inline image links let the downloader rewrite them to local files.
fn article_body(container: ElementRef<'_>, base_url: &Url) -> Result<(Option<String>, Vec<Url>)> {
    ensure_html_bounded(*container, MAX_HTML_DEPTH, MAX_HTML_NODES)?;
    let images = Arc::new(Mutex::new(Vec::<Url>::new()));
    let handler_images = Arc::clone(&images);
    let base_url = base_url.clone();
    let converter = HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style"])
        .add_handler(
            vec!["img"],
            move |_handlers: &dyn Handlers, element: &Element<'_>| -> Option<HandlerResult> {
                let url =
                    ["data-src", "data-original", "src"]
                        .into_iter()
                        .find_map(|attribute| {
                            element
                                .node
                                .attr(attribute)
                                .as_deref()
                                .and_then(|raw| reviewed_media_url(raw, &base_url))
                        })?;
                let mut images = handler_images.lock().ok()?;
                if !images.iter().any(|existing| existing == &url) {
                    images.push(url.clone());
                }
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

/// Resolves relative and protocol-relative media URLs against the post page,
/// upgrades plain HTTP, and checks the reviewed allowlist. Only the host is
/// logged; full media URLs stay private.
fn reviewed_media_url(raw: &str, base: &Url) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 4096 {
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
            tracing::debug!(host, "skipping unreviewed Jandan media host");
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
