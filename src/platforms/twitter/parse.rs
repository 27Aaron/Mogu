use std::collections::HashSet;

use serde_json::Value;
use url::Url;

use crate::{
    error::{Error, Result},
    model::{MediaItem, MediaKind, PlatformId, Post, PostKind},
};

const MAX_MEDIA_URL_LEN: usize = 4096;
const TITLE_MAX_CHARS: usize = 100;
const MAX_FALLBACK_DEPTH: usize = 2;
const ALLOWED_MEDIA_HOSTS: &[&str] = &["pbs.twimg.com", "video.twimg.com"];

pub fn is_reviewed_media_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    ALLOWED_MEDIA_HOSTS.contains(&host.as_str())
}

/// Parse a `TweetResultByRestId` GraphQL response into a normalized post.
pub fn parse_tweet(payload: &[u8], raw_url: &Url, id: &str) -> Result<Post> {
    let root: Value = serde_json::from_slice(payload).map_err(|_| Error::UpstreamChanged)?;

    if let Some(errors) = root.get("errors").and_then(Value::as_array)
        && !errors.is_empty()
    {
        let message = errors
            .first()
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let lower = message.to_ascii_lowercase();
        if lower.contains("not found") || lower.contains("does not exist") {
            return Err(Error::NotFound);
        }
        if lower.contains("suspended") || lower.contains("withheld") {
            return Err(Error::ContentUnavailable(message.to_owned()));
        }
        return Err(Error::UpstreamChanged);
    }

    let result = root
        .get("data")
        .and_then(|data| data.get("tweetResult"))
        .and_then(|tweet_result| tweet_result.get("result"))
        .filter(|result| !result.is_null())
        .ok_or(Error::NotFound)?;

    parse_result(result, raw_url, id, 0)
}

fn parse_result(result: &Value, raw_url: &Url, id: &str, depth: usize) -> Result<Post> {
    let typename = result
        .get("__typename")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if typename == "TweetTombstone" {
        return Err(Error::ContentUnavailable(
            "该推文受限制，需要登录或保存 Cookie 后查看".into(),
        ));
    }

    let tweet_obj = result
        .get("tweet")
        .filter(|value| value.is_object())
        .unwrap_or(result);
    let Some(legacy) = tweet_obj
        .get("legacy")
        .or_else(|| result.get("legacy"))
        .filter(|value| value.is_object())
    else {
        if let Some(reason) = result.get("reason").and_then(Value::as_str) {
            return Err(map_reason(reason));
        }
        return Err(Error::UpstreamChanged);
    };

    let actual_id = tweet_obj
        .get("rest_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(id);

    let legacy_entities = legacy.get("entities").filter(|value| value.is_object());
    let note_tweet = tweet_obj
        .get("note_tweet")
        .or_else(|| result.get("note_tweet"));
    let note_result = note_tweet
        .and_then(|note| note.get("note_tweet_results"))
        .and_then(|results| results.get("result"));
    let note_text = note_result
        .and_then(|result| result.get("text"))
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty());
    let note_entity_set = note_result.and_then(|result| result.get("entity_set"));

    let full_text = note_text
        .or_else(|| legacy.get("full_text").and_then(Value::as_str))
        .or_else(|| legacy.get("text").and_then(Value::as_str))
        .unwrap_or_default();

    let media_values = media_values_from(legacy, note_entity_set);
    let content = clean_text(full_text, &media_values, legacy_entities, note_entity_set);

    let mut media = collect_media(&media_values, raw_url)?;
    if media.is_empty() && depth < MAX_FALLBACK_DEPTH {
        for key in ["retweeted_status_result", "quoted_status_result"] {
            let Some(original) = legacy
                .get(key)
                .or_else(|| result.get(key))
                .and_then(|value| value.get("result"))
                .filter(|value| !value.is_null())
            else {
                continue;
            };
            media = extract_media_from_result(original, raw_url, depth + 1)?;
            if !media.is_empty() {
                break;
            }
        }
    }
    dedupe_media(&mut media);

    if content.is_empty() && media.is_empty() {
        return Err(Error::MediaUnavailable);
    }

    let author = extract_author(tweet_obj).or_else(|| extract_author(result));
    let kind = classify_media(&media);
    let title = first_line(&content);

    Ok(Post {
        platform: PlatformId::Twitter,
        id: actual_id.to_owned(),
        kind,
        title,
        content,
        raw_url: raw_url.to_string(),
        author,
        media,
    })
}

fn media_values_from<'a>(legacy: &'a Value, note_entity_set: Option<&'a Value>) -> Vec<&'a Value> {
    for container in [
        legacy.get("extended_entities"),
        legacy.get("entities"),
        note_entity_set,
    ] {
        if let Some(items) = container
            .and_then(|container| container.get("media"))
            .and_then(Value::as_array)
            && !items.is_empty()
        {
            return items.iter().collect();
        }
    }
    Vec::new()
}

fn extract_media_from_result(result: &Value, base: &Url, depth: usize) -> Result<Vec<MediaItem>> {
    if depth > MAX_FALLBACK_DEPTH {
        return Ok(Vec::new());
    }
    let obj = result
        .get("tweet")
        .filter(|value| value.is_object())
        .unwrap_or(result);
    let Some(legacy) = obj.get("legacy").filter(|value| value.is_object()) else {
        return Ok(Vec::new());
    };
    let values = media_values_from(legacy, None);
    let media = collect_media(&values, base)?;
    if !media.is_empty() {
        return Ok(media);
    }
    if let Some(next) = legacy
        .get("retweeted_status_result")
        .or_else(|| legacy.get("quoted_status_result"))
        .and_then(|value| value.get("result"))
        .filter(|value| !value.is_null())
    {
        return extract_media_from_result(next, base, depth + 1);
    }
    Ok(Vec::new())
}

fn collect_media(values: &[&Value], base: &Url) -> Result<Vec<MediaItem>> {
    let mut media = Vec::new();
    for value in values {
        if let Some(item) = parse_media_item(value, base)? {
            media.push(item);
        }
    }
    Ok(media)
}

fn parse_media_item(item: &Value, base: &Url) -> Result<Option<MediaItem>> {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
    let original_info = item.get("original_info");
    let width = original_info
        .and_then(|info| info.get("width"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let height = original_info
        .and_then(|info| info.get("height"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let raw_media_url = item
        .get("media_url_https")
        .and_then(Value::as_str)
        .filter(|url| !url.trim().is_empty());

    match kind {
        "photo" => {
            let Some(raw) = raw_media_url else {
                return Err(Error::UpstreamChanged);
            };
            let Some(url) = sized_media_url(raw, base, "orig") else {
                return Ok(None);
            };
            let thumb = sized_media_url(raw, base, "small").map(|url| url.to_string());
            Ok(Some(MediaItem::image(
                url.to_string(),
                thumb,
                width,
                height,
            )))
        }
        "video" | "animated_gif" => {
            let Some(video_info) = item.get("video_info") else {
                return Err(Error::UpstreamChanged);
            };
            let variants = video_info
                .get("variants")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let Some((primary, backups)) = select_mp4_variants(&variants, base) else {
                return Ok(None);
            };
            let thumb = raw_media_url
                .and_then(|raw| sized_media_url(raw, base, "medium"))
                .map(|url| url.to_string());
            let duration_millis = video_info
                .get("duration_millis")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let duration = (duration_millis > 0).then_some(duration_millis as f64 / 1000.0);

            if kind == "animated_gif" {
                Ok(Some(MediaItem {
                    kind: MediaKind::Gif,
                    url: primary,
                    video_url: None,
                    audio_url: None,
                    audio_backup_urls: Vec::new(),
                    thumb_url: thumb,
                    width,
                    height,
                    duration: None,
                    backup_urls: backups,
                }))
            } else {
                Ok(Some(MediaItem::video(
                    primary, thumb, width, height, duration, backups,
                )))
            }
        }
        _ => Ok(None),
    }
}

fn select_mp4_variants(variants: &[Value], base: &Url) -> Option<(String, Vec<String>)> {
    let mut mp4s: Vec<(u64, String)> = Vec::new();
    for variant in variants {
        let Some(raw) = variant.get("url").and_then(Value::as_str) else {
            continue;
        };
        let content_type = variant
            .get("content_type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let is_mp4 = content_type.eq_ignore_ascii_case("video/mp4")
            || (content_type.is_empty() && raw.contains(".mp4"));
        if !is_mp4 {
            continue;
        }
        let Some(url) = normalize_media_url(raw, base) else {
            continue;
        };
        let url_text = url.to_string();
        if mp4s.iter().any(|(_, existing)| *existing == url_text) {
            continue;
        }
        let bitrate = variant
            .get("bitrate")
            .or_else(|| variant.get("bit_rate"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        mp4s.push((bitrate, url_text));
    }
    if mp4s.is_empty() {
        return None;
    }

    if mp4s.iter().any(|(bitrate, _)| *bitrate > 0) {
        mp4s.sort_by_key(|variant| std::cmp::Reverse(variant.0));
        let (_, primary) = mp4s.remove(0);
        let backups = mp4s.into_iter().map(|(_, url)| url).collect();
        Some((primary, backups))
    } else {
        // X lists variants from lowest to highest quality when bitrates are absent.
        let (_, primary) = mp4s.pop()?;
        let backups = mp4s.into_iter().rev().map(|(_, url)| url).collect();
        Some((primary, backups))
    }
}

fn extract_author(value: &Value) -> Option<String> {
    let legacy = value
        .get("core")?
        .get("user_results")?
        .get("result")?
        .get("legacy")?;
    let name = legacy
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty());
    let screen_name = legacy
        .get("screen_name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty());
    match (name, screen_name) {
        (Some(name), Some(screen_name)) => Some(format!("{name} (@{screen_name})")),
        (None, Some(screen_name)) => Some(format!("@{screen_name}")),
        (Some(name), None) => Some(name.to_owned()),
        (None, None) => None,
    }
}

fn clean_text(
    full_text: &str,
    media_values: &[&Value],
    legacy_entities: Option<&Value>,
    note_entity_set: Option<&Value>,
) -> String {
    let mut text = full_text.to_owned();
    for media in media_values {
        if let Some(url) = media.get("url").and_then(Value::as_str)
            && !url.is_empty()
        {
            text = text.replace(url, "");
        }
    }
    for entities in [legacy_entities, note_entity_set].into_iter().flatten() {
        let Some(urls) = entities.get("urls").and_then(Value::as_array) else {
            continue;
        };
        for entity in urls {
            let Some(short) = entity.get("url").and_then(Value::as_str) else {
                continue;
            };
            let expanded = entity
                .get("expanded_url")
                .and_then(Value::as_str)
                .or_else(|| entity.get("display_url").and_then(Value::as_str))
                .unwrap_or(short);
            if expanded != short {
                text = text.replace(short, expanded);
            }
        }
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    decode_html_entities(&normalized).trim().to_owned()
}

fn dedupe_media(media: &mut Vec<MediaItem>) {
    let mut seen = HashSet::new();
    media.retain(|item| seen.insert(item.url.clone()));
}

fn classify_media(media: &[MediaItem]) -> PostKind {
    if media.is_empty() {
        return PostKind::Text;
    }
    if media
        .iter()
        .all(|item| matches!(item.kind, MediaKind::Image | MediaKind::LivePhoto))
    {
        return PostKind::Image;
    }
    if media.iter().all(|item| item.kind == MediaKind::Video) {
        return PostKind::Video;
    }
    PostKind::Mixed
}

fn normalize_media_url(raw: &str, base: &Url) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_MEDIA_URL_LEN {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("data:") || lower.starts_with("javascript:") {
        return None;
    }

    let mut url = if raw.starts_with("//") {
        Url::parse(&format!("https:{raw}")).ok()?
    } else if raw.starts_with("http://") || raw.starts_with("https://") {
        Url::parse(raw).ok()?
    } else {
        base.join(raw).ok()?
    };

    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    url.set_fragment(None);
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let host = url.host_str()?;
    if host.ends_with('.') || !is_reviewed_media_host(host) {
        tracing::debug!(host, "skipping unreviewed Twitter media host");
        return None;
    }
    Some(url)
}

fn sized_media_url(raw: &str, base: &Url, size: &str) -> Option<Url> {
    let mut url = normalize_media_url(raw, base)?;
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key.as_ref() != "name")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in kept {
            query.append_pair(&key, &value);
        }
        query.append_pair("name", size);
    }
    Some(url)
}

fn map_reason(reason: &str) -> Error {
    match reason {
        "Protected" => Error::ContentUnavailable("该账号已保护，无法查看".into()),
        "Suspended" => Error::ContentUnavailable("该账号已被冻结".into()),
        "BounceDeleted" => Error::ContentUnavailable("该推文违反 X 规则，已被移除".into()),
        other if other.eq_ignore_ascii_case("NotFound") => Error::NotFound,
        other => Error::ContentUnavailable(format!("推文不可用: {other}")),
    }
}

fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(TITLE_MAX_CHARS).collect()
}

fn decode_html_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_host_allowlist() {
        assert!(is_reviewed_media_host("pbs.twimg.com"));
        assert!(is_reviewed_media_host("video.twimg.com"));
        assert!(!is_reviewed_media_host("pbs.twimg.com.evil.test"));
        assert!(!is_reviewed_media_host("evil.example.com"));
    }

    #[test]
    fn builds_sized_media_urls() {
        let base = Url::parse("https://x.com/NASA/status/2138009661886365950").unwrap();
        let url = sized_media_url("https://pbs.twimg.com/media/a.jpg", &base, "orig").unwrap();
        assert_eq!(url.as_str(), "https://pbs.twimg.com/media/a.jpg?name=orig");
        let url = sized_media_url(
            "https://pbs.twimg.com/media/a.jpg?format=jpg&name=big",
            &base,
            "small",
        )
        .unwrap();
        assert_eq!(
            url.as_str(),
            "https://pbs.twimg.com/media/a.jpg?format=jpg&name=small"
        );
        assert!(sized_media_url("https://evil.example.com/a.jpg", &base, "orig").is_none());
    }

    #[test]
    fn decodes_entities_and_expands_urls() {
        let text = clean_text(
            "Hello &amp; https://t.co/abc https://t.co/media",
            &[&serde_json::json!({"url": "https://t.co/media"})],
            Some(
                &serde_json::json!({"urls": [{"url": "https://t.co/abc", "expanded_url": "https://example.com/a"}]}),
            ),
            None,
        );
        assert_eq!(text, "Hello & https://example.com/a");
    }
}
