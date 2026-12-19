use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaSource, MediaSourceKind, ResolvedPost},
};

use super::REVIEWED_MEDIA_HOSTS;

pub(super) fn parse_graphql_post(
    canonical_url: &Url,
    post_id: &str,
    payload: &Value,
) -> Result<ResolvedPost> {
    let root = payload
        .as_array()
        .and_then(|arr| arr.first())
        .unwrap_or(payload);
    if root
        .get("errors")
        .and_then(Value::as_array)
        .is_some_and(|e| !e.is_empty())
    {
        return Err(Error::UpstreamChanged);
    }
    let post = root
        .pointer("/data/post")
        .filter(|v| v.is_object())
        .ok_or(Error::NotFound)?;

    let title = post
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let paragraphs = post
        .pointer("/content/bodyModel/paragraphs")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let (markdown, images) = render_paragraphs(paragraphs, title.as_deref().unwrap_or(""));
    let content = (!markdown.is_empty()).then_some(markdown);

    if images.is_empty() {
        return ResolvedPost::new_rich_text(
            PlatformId::Medium,
            post_id,
            canonical_url.clone(),
            title,
            None,
            content,
            Vec::new(),
        );
    }

    let cover_url = images.first().map(|s| s.url.clone());
    let mut resolved = ResolvedPost::new_image_set(
        PlatformId::Medium,
        post_id,
        canonical_url.clone(),
        title,
        cover_url,
        images,
    )?;
    resolved.content = content;
    Ok(resolved)
}

fn render_paragraphs(paragraphs: &[Value], title: &str) -> (String, Vec<MediaSource>) {
    let mut images = Vec::new();
    let mut seen_urls = HashSet::new();
    let mut rendered: Vec<(&str, String)> = Vec::new();
    let mut ordered_count = 0usize;

    for (idx, para) in paragraphs.iter().enumerate() {
        let p_type = para.get("type").and_then(Value::as_str).unwrap_or("");
        let text = para.get("text").and_then(Value::as_str).unwrap_or("");
        if idx == 0 && matches!(p_type, "H2" | "H3" | "H4") && text.trim() == title.trim() {
            continue;
        }

        let Some(mut content) = render_paragraph(para, &mut images, &mut seen_urls) else {
            continue;
        };
        if content.trim().is_empty() {
            continue;
        }

        if p_type == "ULI" {
            content = format!("- {content}");
            ordered_count = 0;
        } else if p_type == "OLI" {
            ordered_count = if rendered.last().is_some_and(|(prev, _)| *prev == "OLI") {
                ordered_count + 1
            } else {
                1
            };
            content = format!("{ordered_count}. {content}");
        } else {
            ordered_count = 0;
        }

        rendered.push((p_type, content));
    }

    let mut out = String::new();
    let mut prev_type = "";
    for (p_type, content) in rendered {
        if !out.is_empty() {
            let consecutive_list =
                matches!(p_type, "ULI" | "OLI") && matches!(prev_type, "ULI" | "OLI");
            out.push_str(if consecutive_list { "\n" } else { "\n\n" });
        }
        out.push_str(&content);
        prev_type = p_type;
    }

    (out.trim().to_owned(), images)
}

fn is_valid_medium_image_id(candidate: &str) -> bool {
    !candidate.is_empty()
        && candidate.len() <= 128
        && !candidate.contains("..")
        && candidate
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'*' | b'_' | b'-' | b'.'))
}

fn render_paragraph(
    para: &Value,
    images: &mut Vec<MediaSource>,
    seen_urls: &mut HashSet<Url>,
) -> Option<String> {
    let p_type = para.get("type").and_then(Value::as_str).unwrap_or("");
    let text = para.get("text").and_then(Value::as_str).unwrap_or("");

    if p_type == "IMG" {
        let meta = para.get("metadata")?;
        let image_id = meta.get("id").and_then(Value::as_str)?.trim();
        if !is_valid_medium_image_id(image_id) {
            return None;
        }
        let raw_url = format!("https://miro.medium.com/v2/{image_id}");
        let url = Url::parse(&raw_url).ok()?;
        if !is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS) {
            return None;
        }
        let width = meta
            .get("originalWidth")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        let height = meta
            .get("originalHeight")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        if seen_urls.insert(url.clone()) {
            images.push(
                MediaSource::new(url.clone())
                    .with_provenance(MediaSourceKind::Direct)
                    .with_dimensions(width, height),
            );
        }
        let mut md = format!("![]({})", url.as_str());
        let caption = text.trim();
        if !caption.is_empty() {
            md.push_str(&format!("\n*{caption}*"));
        }
        return Some(md);
    }

    if p_type == "PRE" {
        let lang = para
            .pointer("/codeBlockMetadata/lang")
            .and_then(Value::as_str)
            .unwrap_or("");
        return Some(format!("```{lang}\n{text}\n```"));
    }

    if p_type == "IFRAME" {
        let media = para.pointer("/iframe/mediaResource")?;
        let href = media
            .get("href")
            .or_else(|| media.get("iframeSrc"))
            .and_then(Value::as_str)?;
        let label = media.get("title").and_then(Value::as_str).unwrap_or(href);
        return Some(format!("[{label}]({href})"));
    }

    let markups = para
        .get("markups")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    if p_type == "MIXTAPE_EMBED" {
        let href = para
            .pointer("/mixtapeMetadata/href")
            .and_then(Value::as_str);
        let linked = render_markups(text, markups);
        return Some(match href {
            Some(h) if !h.is_empty() => format!("[{linked}]({h})"),
            _ => linked,
        });
    }

    let body = render_markups(text, markups);
    Some(match p_type {
        "H2" => format!("## {body}"),
        "H3" => format!("### {body}"),
        "H4" => format!("#### {body}"),
        "BQ" | "PQ" => body
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => body,
    })
}

// Medium markup offsets are UTF-16 code units.
fn render_markups(text: &str, markups: &[Value]) -> String {
    if markups.is_empty() {
        return text.to_owned();
    }
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let len = utf16.len();
    let mut openings: HashMap<usize, Vec<(usize, usize, String)>> = HashMap::new();
    let mut closings: HashMap<usize, Vec<(usize, usize, String)>> = HashMap::new();
    let mut boundaries = BTreeSet::new();

    for (idx, m) in markups.iter().enumerate() {
        let (open, close) = match m.get("type").and_then(Value::as_str) {
            Some("STRONG") => ("**".to_owned(), "**".to_owned()),
            Some("EM") => ("*".to_owned(), "*".to_owned()),
            Some("CODE") => ("`".to_owned(), "`".to_owned()),
            Some("A") => {
                let Some(href) = m
                    .get("href")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                ("[".to_owned(), format!("]({href})"))
            }
            _ => continue,
        };
        let mut start = (m.get("start").and_then(Value::as_u64).unwrap_or(0) as usize).min(len);
        let mut end = (m.get("end").and_then(Value::as_u64).unwrap_or(0) as usize).min(len);
        if start >= end {
            continue;
        }
        let selected = String::from_utf16_lossy(&utf16[start..end]);
        let trimmed_start = selected.trim_start();
        let left_ws: usize = selected[..selected.len() - trimmed_start.len()]
            .encode_utf16()
            .count();
        let trimmed_end = selected.trim_end();
        let right_ws: usize = selected[trimmed_end.len()..].encode_utf16().count();
        start = start.saturating_add(left_ws);
        end = end.saturating_sub(right_ws);
        if start >= end {
            continue;
        }
        boundaries.insert(start);
        boundaries.insert(end);
        openings.entry(start).or_default().push((end, idx, open));
        closings.entry(end).or_default().push((start, idx, close));
    }

    let mut out = String::with_capacity(text.len() + 32);
    let mut pos = 0usize;
    for boundary in boundaries {
        out.push_str(&String::from_utf16_lossy(&utf16[pos..boundary]));
        if let Some(mut closes) = closings.remove(&boundary) {
            closes.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            for (_, _, marker) in closes {
                out.push_str(&marker);
            }
        }
        if let Some(mut opens) = openings.remove(&boundary) {
            opens.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            for (_, _, marker) in opens {
                out.push_str(&marker);
            }
        }
        pos = boundary;
    }
    out.push_str(&String::from_utf16_lossy(&utf16[pos..]));
    out
}
