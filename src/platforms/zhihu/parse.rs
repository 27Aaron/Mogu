use std::collections::HashSet;

use scraper::{Html, Selector};
use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost},
    platforms::util::convert_html_bounded,
};

use super::REVIEWED_MEDIA_HOSTS;

pub(super) fn parse_qa_answer(
    canonical_url: &Url,
    answer_id: &str,
    data: &Value,
) -> Result<ResolvedPost> {
    let title = data
        .pointer("/question/title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let html = data
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    build_html_rich_post(canonical_url, answer_id, title, html)
}

pub(super) fn parse_question_only(
    canonical_url: &Url,
    question_id: &str,
    data: &Value,
) -> Result<ResolvedPost> {
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let detail = data
        .get("detail")
        .and_then(Value::as_str)
        .unwrap_or_default();
    build_html_rich_post(canonical_url, question_id, title, detail)
}

pub(super) fn parse_zhuanlan(
    canonical_url: &Url,
    article_id: &str,
    data: &Value,
) -> Result<ResolvedPost> {
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let html = data
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    build_html_rich_post(canonical_url, article_id, title, html)
}

pub(super) fn parse_pin(canonical_url: &Url, pin_id: &str, data: &Value) -> Result<ResolvedPost> {
    let items = data
        .get("content")
        .and_then(Value::as_array)
        .ok_or(Error::UpstreamChanged)?;

    let mut title: Option<String> = None;
    let mut text_parts: Vec<String> = Vec::new();
    let mut media: Vec<MediaItem> = Vec::new();
    let mut seen = HashSet::new();

    for entry in items {
        match entry.get("type").and_then(Value::as_str) {
            Some("text") => {
                if title.is_none() {
                    title = entry
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                }
                if let Some(raw) = entry.get("content").and_then(Value::as_str)
                    && !raw.trim().is_empty()
                {
                    let md = convert_html_bounded(raw)?;
                    if !md.trim().is_empty() {
                        text_parts.push(md.trim().to_owned());
                    }
                }
            }
            Some("image") => {
                let raw_url = entry
                    .get("original_url")
                    .or_else(|| entry.get("url"))
                    .and_then(Value::as_str);
                if let Some(url) = raw_url.and_then(parse_reviewed_https)
                    && seen.insert(url.clone())
                {
                    let thumb = entry
                        .get("url")
                        .and_then(Value::as_str)
                        .and_then(parse_reviewed_https)
                        .filter(|u| *u != url);
                    let width = entry
                        .get("width")
                        .and_then(Value::as_u64)
                        .and_then(|v| u32::try_from(v).ok())
                        .filter(|v| *v > 0);
                    let height = entry
                        .get("height")
                        .and_then(Value::as_u64)
                        .and_then(|v| u32::try_from(v).ok())
                        .filter(|v| *v > 0);
                    media.push(MediaItem::Image {
                        source: MediaSource::new(url)
                            .with_provenance(MediaSourceKind::Direct)
                            .with_dimensions(width, height)
                            .with_thumb_url(thumb),
                    });
                }
            }
            Some("video") => {
                if let Some(video_info) = entry.get("video_info")
                    && let Some(playlist) = video_info.get("playlist").and_then(Value::as_object)
                {
                    let thumb = video_info
                        .get("thumbnail")
                        .and_then(Value::as_str)
                        .and_then(parse_reviewed_https);
                    let duration = video_info
                        .get("duration")
                        .and_then(Value::as_u64)
                        .filter(|s| *s > 0);
                    let mut sources = Vec::new();
                    for v in playlist.values() {
                        if let Some(url) = v
                            .get("url")
                            .and_then(Value::as_str)
                            .and_then(parse_reviewed_https)
                            && seen.insert(url.clone())
                        {
                            let width = v
                                .get("width")
                                .and_then(Value::as_u64)
                                .and_then(|n| u32::try_from(n).ok())
                                .filter(|n| *n > 0);
                            let height = v
                                .get("height")
                                .and_then(Value::as_u64)
                                .and_then(|n| u32::try_from(n).ok())
                                .filter(|n| *n > 0);
                            sources.push(
                                MediaSource::new(url)
                                    .with_provenance(MediaSourceKind::Direct)
                                    .with_dimensions(width, height)
                                    .with_duration_secs(duration)
                                    .with_thumb_url(thumb.clone()),
                            );
                        }
                    }
                    if !sources.is_empty() {
                        let primary = sources.remove(0);
                        media.push(MediaItem::Video {
                            primary,
                            fallbacks: sources,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    let content = (!text_parts.is_empty()).then(|| text_parts.join("\n\n"));
    if media.is_empty() {
        return ResolvedPost::new_text(
            PlatformId::Zhihu,
            pin_id,
            canonical_url.clone(),
            title,
            content,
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
            PlatformId::Zhihu,
            pin_id,
            canonical_url.clone(),
            title,
            cover_url,
            images,
        )?
    } else if media.len() == 1 && matches!(media.first(), Some(MediaItem::Video { .. })) {
        let MediaItem::Video { primary, fallbacks } = media.remove(0) else {
            unreachable!("checked first item is MediaItem::Video");
        };
        ResolvedPost::new_video(
            PlatformId::Zhihu,
            pin_id,
            canonical_url.clone(),
            title,
            cover_url,
            primary,
            fallbacks,
        )
    } else {
        ResolvedPost::new_mixed(
            PlatformId::Zhihu,
            pin_id,
            canonical_url.clone(),
            title,
            cover_url,
            media,
        )?
    };
    post.content = content;
    Ok(post)
}

pub(super) fn extract_daily_origin_url(body_html: &str) -> Option<Url> {
    static LINK_SEL: std::sync::OnceLock<Selector> = std::sync::OnceLock::new();
    let selector = LINK_SEL.get_or_init(|| Selector::parse("a[href]").expect("constant selector"));
    let document = Html::parse_fragment(body_html);
    for el in document.select(selector) {
        let text: String = el.text().collect();
        // "查看知乎原文" is a verbatim upstream link label in Zhihu Daily HTML; do not translate.
        if text.contains("查看知乎原文")
            && let Some(href) = el.value().attr("href")
            && let Ok(url) = Url::parse(href.trim())
        {
            return Some(url);
        }
    }
    None
}

fn build_html_rich_post(
    canonical_url: &Url,
    post_id: &str,
    title: Option<String>,
    html: &str,
) -> Result<ResolvedPost> {
    let images = extract_html_images(html);
    let markdown = if html.trim().is_empty() {
        None
    } else {
        let converted = convert_html_bounded(html)?;
        let trimmed = converted.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    };

    if images.is_empty() {
        return ResolvedPost::new_rich_text(
            PlatformId::Zhihu,
            post_id,
            canonical_url.clone(),
            title,
            None,
            markdown,
            Vec::new(),
        );
    }

    let cover_url = images.first().map(|s| s.url.clone());
    let mut post = ResolvedPost::new_image_set(
        PlatformId::Zhihu,
        post_id,
        canonical_url.clone(),
        title,
        cover_url,
        images,
    )?;
    post.content = markdown;
    Ok(post)
}

fn extract_html_images(html: &str) -> Vec<MediaSource> {
    static IMG_SEL: std::sync::OnceLock<Selector> = std::sync::OnceLock::new();
    let selector = IMG_SEL.get_or_init(|| Selector::parse("img").expect("constant selector"));
    let document = Html::parse_fragment(html);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for el in document.select(selector) {
        let raw = el
            .value()
            .attr("data-original")
            .or_else(|| el.value().attr("data-actualsrc"))
            .or_else(|| el.value().attr("src"))
            .unwrap_or_default();
        if raw.is_empty() || raw.starts_with("data:image/svg") || raw.contains("/equation") {
            continue;
        }
        if let Some(url) = parse_reviewed_https(raw)
            && seen.insert(url.clone())
        {
            out.push(MediaSource::new(url).with_provenance(MediaSourceKind::Direct));
        }
    }
    out
}

fn parse_reviewed_https(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS).then_some(url)
}
