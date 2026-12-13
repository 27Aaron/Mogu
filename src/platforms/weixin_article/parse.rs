//! Map Weixin Official Account article HTML into normalized posts.

use std::sync::{Arc, Mutex};

use htmd::{
    HtmlToMarkdown,
    element_handler::{Element, HandlerResult, Handlers},
};
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaSource, MediaSourceKind, ResolvedPost, VideoCodec},
};

use super::hosts::REVIEWED_MEDIA_HOSTS;

// Upstream Weixin renders these notices in Simplified Chinese. The literals
// below are matched verbatim against live pages, so they must not be
// translated; a mismatch would silently disable the check.
const RATE_LIMIT_MARKERS: &[&str] = &[
    "访问过于频繁",
    "操作过于频繁",
    "操作频繁",
    "当前环境异常",
    "环境异常",
];

/// Verbatim upstream notices; see [`RATE_LIMIT_MARKERS`].
const UNAVAILABLE_MARKERS: &[&str] = &[
    "该内容已被发布者删除",
    "此内容因违规无法查看",
    "内容已被删除",
    "该公众号已迁移",
    "此内容被多人投诉",
    "链接已过期",
    "该内容暂时无法查看",
    "请在微信客户端打开链接",
];

pub(super) fn build_post(html: &str, canonical_url: Url, post_id: String) -> Result<ResolvedPost> {
    let document = Html::parse_document(html);

    // A missing content container means the page is not a normal article. Check
    // explicit upstream messages before reporting a structural change.
    let Some(container) = find_content_container(&document) else {
        check_page_state(html)?;
        return Err(Error::UpstreamChanged);
    };

    let title = article_title(&document);
    let cover_url = article_cover(&document);
    let (content, image_urls) = article_body(container);

    let mut images = image_urls.into_iter().map(image_source).collect::<Vec<_>>();

    if images.is_empty() {
        // Some articles (for example, cover-only notices) have no body images.
        if let Some(cover) = cover_url.clone() {
            images.push(image_source(cover));
        }
    }
    if images.is_empty() {
        return Err(Error::MediaUnavailable);
    }

    let post = ResolvedPost::new_image_set(
        PlatformId::WeixinArticle,
        post_id,
        canonical_url,
        title,
        cover_url,
        images,
    )?;
    Ok(post.with_content(content))
}

/// Rejects pages that render an explicit unavailable or rate-limit message.
pub(super) fn check_page_state(html: &str) -> Result<()> {
    if RATE_LIMIT_MARKERS
        .iter()
        .any(|marker| html.contains(marker))
    {
        return Err(Error::RateLimited);
    }
    if UNAVAILABLE_MARKERS
        .iter()
        .any(|marker| html.contains(marker))
    {
        return Err(Error::NotFound);
    }
    Ok(())
}

fn article_title(document: &Html) -> Option<String> {
    let title_selector =
        Selector::parse("#activity-name").expect("constant title selector must compile");
    if let Some(title) = document.select(&title_selector).next().and_then(|element| {
        let text = element.text().collect::<String>();
        normalize_whitespace(&text)
    }) {
        return Some(title);
    }
    meta_content(document, &["og:title", "twitter:title"])
}

fn article_cover(document: &Html) -> Option<Url> {
    meta_content(document, &["og:image", "twitter:image"]).and_then(|raw| reviewed_media_url(&raw))
}

fn meta_content(document: &Html, keys: &[&str]) -> Option<String> {
    let selector = Selector::parse("meta").expect("constant meta selector must compile");
    for element in document.select(&selector) {
        let value = element.value();
        let name = value
            .attr("property")
            .or_else(|| value.attr("name"))
            .or_else(|| value.attr("itemprop"));
        let Some(name) = name else { continue };
        if !keys.iter().any(|key| name.eq_ignore_ascii_case(key)) {
            continue;
        }
        if let Some(content) = value.attr("content").and_then(normalize_whitespace) {
            return Some(content);
        }
    }
    None
}

fn find_content_container(document: &Html) -> Option<ElementRef<'_>> {
    for selector in ["#js_content", ".rich_media_content"] {
        let selector = Selector::parse(selector).expect("constant content selector must compile");
        if let Some(element) = document.select(&selector).next() {
            return Some(element);
        }
    }
    None
}

/// Converts the article body to Markdown and collects reviewed images in the
/// same document order. Each image is emitted inline as a Markdown image so the
/// downloader can rewrite it to the saved local filename later.
fn article_body(container: ElementRef<'_>) -> (Option<String>, Vec<Url>) {
    let images = Arc::new(Mutex::new(Vec::<Url>::new()));
    let handler_images = Arc::clone(&images);
    let converter = HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style"])
        .add_handler(
            vec!["img"],
            move |_handlers: &dyn Handlers, element: &Element<'_>| -> Option<HandlerResult> {
                let url = element
                    .node
                    .attr("data-src")
                    .as_deref()
                    .and_then(reviewed_media_url)
                    .or_else(|| {
                        element
                            .node
                            .attr("src")
                            .as_deref()
                            .and_then(reviewed_media_url)
                    })?;
                let mut images = handler_images.lock().ok()?;
                if !images.iter().any(|existing| existing == &url) {
                    images.push(url.clone());
                }
                Some(format!("![圖片]({url})").into())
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
    (content, image_urls)
}

/// Collapses excess blank lines while preserving Markdown block structure.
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

/// Normalizes a protocol-relative or plain-HTTP media URL and checks it against
/// the reviewed allowlist. Only the host is logged; signed URLs stay private.
fn reviewed_media_url(raw: &str) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 4096 {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("data:") || lower.starts_with("javascript:") {
        return None;
    }

    let candidate = if let Some(rest) = raw.strip_prefix("//") {
        format!("https://{rest}")
    } else if lower.starts_with("http://") {
        format!("https://{}", &raw["http://".len()..])
    } else {
        raw.to_owned()
    };

    let mut url = Url::parse(&candidate).ok()?;
    url.set_fragment(None);
    if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
        return None;
    }
    if !is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS) {
        if let Some(host) = url.host_str() {
            tracing::debug!(host, "skipping unreviewed Weixin article media host");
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
    }
}

fn normalize_whitespace(raw: &str) -> Option<String> {
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!normalized.is_empty()).then_some(normalized)
}
