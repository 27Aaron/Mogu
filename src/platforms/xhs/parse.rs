use std::collections::HashSet;

use regex::Regex;
use scraper::{Html, Selector};
use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost},
};

use super::{REVIEWED_MEDIA_HOSTS, share::canonical_note_url};

pub(super) fn extract_initial_state(html: &str) -> Result<Value> {
    let doc = Html::parse_document(html);
    let selector = Selector::parse("script").map_err(|_| Error::UpstreamChanged)?;
    for script in doc.select(&selector) {
        let raw: String = script.text().collect();
        let trimmed = raw.trim();
        let Some(after) = trimmed.strip_prefix("window.__INITIAL_STATE__=") else {
            continue;
        };
        let cleaned = sanitize_js_state(after.trim().trim_end_matches(';'));
        if let Ok(value) = serde_json::from_str::<Value>(&cleaned) {
            return Ok(value);
        }
    }
    Err(Error::UpstreamChanged)
}

fn sanitize_js_state(raw: &str) -> String {
    // Replace bare JS `undefined` tokens only outside double-quoted string literals
    // so titles/descriptions containing the word "undefined" are preserved verbatim.
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut in_string = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if b == b'\\' && i + 1 < bytes.len() {
                let next_end = if bytes[i + 1].is_ascii() {
                    i + 2
                } else {
                    raw[i + 1..]
                        .chars()
                        .next()
                        .map_or(bytes.len(), |c| i + 1 + c.len_utf8())
                };
                out.push_str(&raw[i..next_end]);
                i = next_end;
                continue;
            }
            if b == b'"' {
                in_string = false;
            }
            let ch = raw[i..].chars().next().expect("valid utf-8 boundary");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push('"');
            i += 1;
            continue;
        }
        if raw[i..].starts_with("undefined") {
            let prev_ok = i == 0 || !is_js_ident_byte(bytes[i - 1]);
            let after = i + "undefined".len();
            let next_ok = after == bytes.len() || !is_js_ident_byte(bytes[after]);
            if prev_ok && next_ok {
                out.push_str("null");
                i = after;
                continue;
            }
        }
        if raw[i..].starts_with("new Set([")
            && (i == 0 || !is_js_ident_byte(bytes[i - 1]))
            && let Some(end_offset) = find_js_array_literal_end(raw, i + "new Set(".len())
            && raw[end_offset..].starts_with(')')
        {
            out.push_str(&raw[i + "new Set(".len()..end_offset]);
            i = end_offset + 1;
            continue;
        }
        let ch = raw[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn find_js_array_literal_end(raw: &str, start: usize) -> Option<usize> {
    let bytes = raw.as_bytes();
    if bytes.get(start) != Some(&b'[') {
        return None;
    }
    let mut in_string = false;
    let mut escaped = false;
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            i += 1;
            continue;
        }
        if b == b'[' {
            return None;
        }
        if b == b']' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

fn is_js_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

pub(super) fn parse_initial_state(note_id: &str, state: &Value) -> Result<ResolvedPost> {
    let note = if let Some(h5) = state
        .pointer("/noteData/data/noteData")
        .filter(|v| v.is_object())
    {
        h5
    } else if let Some(pc) = state.get("note").filter(|v| v.is_object()) {
        let first_id = pc
            .get("firstNoteId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(note_id);
        pc.get("noteDetailMap")
            .and_then(|map| map.get(first_id))
            .and_then(|entry| entry.get("note"))
            .filter(|v| v.is_object())
            .ok_or(Error::LoginRequired)?
    } else {
        return Err(Error::LoginRequired);
    };

    let title = note
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let desc = note
        .get("desc")
        .and_then(Value::as_str)
        .map(clean_xhs_hashtags)
        .filter(|s| !s.is_empty());
    let canonical_url = canonical_note_url(note_id)?;
    let image_list = note
        .get("imageList")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    if let Some(video) = note.get("video").filter(|v| v.is_object()) {
        let stream_map = video
            .pointer("/media/stream")
            .ok_or(Error::MediaUnavailable)?;
        let streams = select_best_stream_list(stream_map).ok_or(Error::MediaUnavailable)?;
        let cover_url = image_list
            .first()
            .and_then(pick_image_url)
            .and_then(|raw| parse_reviewed_https(&raw));

        let mut sources = Vec::new();
        let mut seen = HashSet::new();
        for s in streams {
            let Some(url) = s
                .get("masterUrl")
                .and_then(Value::as_str)
                .and_then(parse_reviewed_https)
            else {
                continue;
            };
            if !seen.insert(url.clone()) {
                continue;
            }
            let width = s
                .get("width")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| *v > 0);
            let height = s
                .get("height")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| *v > 0);
            let duration = s
                .get("duration")
                .and_then(Value::as_u64)
                .map(|ms| if ms > 10_000 { ms / 1000 } else { ms })
                .filter(|secs| *secs > 0);
            sources.push(
                MediaSource::new(url)
                    .with_provenance(MediaSourceKind::Direct)
                    .with_dimensions(width, height)
                    .with_duration_secs(duration)
                    .with_thumb_url(cover_url.clone()),
            );
        }
        if sources.is_empty() {
            return Err(Error::MediaUnavailable);
        }
        let primary = sources.remove(0);
        let mut post = ResolvedPost::new_video(
            PlatformId::Xhs,
            note_id,
            canonical_url,
            title,
            cover_url,
            primary,
            sources,
        );
        post.content = desc;
        return Ok(post);
    }

    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for img in image_list {
        let width = img
            .get("width")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        let height = img
            .get("height")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        let Some(raw_img) = pick_image_url(img) else {
            continue;
        };
        let Some(reviewed_raw) = parse_reviewed_https(&raw_img) else {
            continue;
        };
        let orig_img_raw = watermark_free_image_url(reviewed_raw.as_str());
        let still_url = parse_reviewed_https(&orig_img_raw).unwrap_or(reviewed_raw);

        if img.get("livePhoto").and_then(Value::as_bool) == Some(true)
            && let Some(stream_map) = img.get("stream")
            && let Some(streams) = select_best_stream_list(stream_map)
            && let Some(video_url) = streams
                .first()
                .and_then(|s| s.get("masterUrl"))
                .and_then(Value::as_str)
                .and_then(parse_reviewed_https)
        {
            if seen.insert(video_url.clone()) {
                let still_src = MediaSource::new(still_url.clone())
                    .with_provenance(MediaSourceKind::Direct)
                    .with_dimensions(width, height);
                let video_src = MediaSource::new(video_url)
                    .with_provenance(MediaSourceKind::Direct)
                    .with_dimensions(width, height)
                    .with_thumb_url(Some(still_url));
                items.push(MediaItem::live_photo(still_src, video_src));
            }
            continue;
        }

        if seen.insert(still_url.clone()) {
            let thumb = pick_thumb_url(img)
                .and_then(|raw| parse_reviewed_https(&raw))
                .filter(|u| *u != still_url);
            items.push(MediaItem::Image {
                source: MediaSource::new(still_url)
                    .with_provenance(MediaSourceKind::Direct)
                    .with_dimensions(width, height)
                    .with_thumb_url(thumb),
            });
        }
    }

    if items.is_empty() {
        return ResolvedPost::new_text(PlatformId::Xhs, note_id, canonical_url, title, desc);
    }

    let cover_url = items.iter().find_map(|item| match item {
        MediaItem::Image { source } => Some(source.url.clone()),
        MediaItem::LivePhoto { image, .. } => Some(image.url.clone()),
        _ => None,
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
            PlatformId::Xhs,
            note_id,
            canonical_url,
            title,
            cover_url,
            images,
        )?
    } else {
        ResolvedPost::new_mixed(
            PlatformId::Xhs,
            note_id,
            canonical_url,
            title,
            cover_url,
            items,
        )?
    };
    post.content = desc;
    Ok(post)
}

fn select_best_stream_list(stream_map: &Value) -> Option<&[Value]> {
    for codec in ["h264", "av1", "h265", "h266"] {
        if let Some(arr) = stream_map
            .get(codec)
            .and_then(Value::as_array)
            .filter(|list| !list.is_empty())
        {
            return Some(arr.as_slice());
        }
    }
    None
}

fn pick_image_url(image: &Value) -> Option<String> {
    image
        .get("urlDefault")
        .or_else(|| image.get("url"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn pick_thumb_url(image: &Value) -> Option<String> {
    if let Some(pre) = image
        .get("urlPre")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(pre.to_owned());
    }
    if let Some(info_list) = image.get("infoList").and_then(Value::as_array) {
        for info in info_list {
            if info.get("imageScene").and_then(Value::as_str) == Some("H5_PRV")
                && let Some(url) = info.get("url").and_then(Value::as_str)
            {
                return Some(url.to_owned());
            }
        }
    }
    None
}

pub(super) fn watermark_free_image_url(img_url: &str) -> String {
    let Ok(parsed) = Url::parse(img_url) else {
        return img_url.to_owned();
    };
    let path_before_bang = parsed.path().split('!').next().unwrap_or(parsed.path());
    static TRACE_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = TRACE_RE
        .get_or_init(|| Regex::new(r"/[a-f0-9]{32}/(.+)").expect("constant XHS trace_id regex"));
    let trace_id = regex
        .captures(path_before_bang)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str())
        .unwrap_or_else(|| path_before_bang.trim_start_matches('/'));
    if trace_id.is_empty() {
        return img_url.to_owned();
    }
    format!("https://sns-img-hw.xhscdn.com/{trace_id}?imageView2/format/jpg")
}

pub(super) fn clean_xhs_hashtags(desc: &str) -> String {
    static TAG_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    // "[话题]#" is a verbatim upstream Simplified Chinese marker; do not translate.
    let regex = TAG_RE.get_or_init(|| {
        Regex::new(r" ?#([^#\[\]]+)\[话题\]# ?").expect("constant XHS hashtag regex")
    });
    regex.replace_all(desc, " #$1 ").trim().to_owned()
}

fn parse_reviewed_https(raw: &str) -> Option<Url> {
    let trimmed = raw.trim();
    let normalized = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_owned()
    };
    let mut url = Url::parse(&normalized).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::sanitize_js_state;

    #[test]
    fn sanitize_js_state_preserves_undefined_inside_string_literals() {
        let raw =
            r#"{"title":"behavior is undefined here","missing":undefined,"tags":new Set(["a"])}"#;
        let cleaned = sanitize_js_state(raw);
        let parsed: serde_json::Value = serde_json::from_str(&cleaned).unwrap();
        assert_eq!(parsed["title"], "behavior is undefined here");
        assert!(parsed["missing"].is_null());
        assert_eq!(parsed["tags"], serde_json::json!(["a"]));
    }
}
