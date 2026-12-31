use std::collections::HashSet;

use serde_json::Value;
use url::Url;

use crate::{
    error::{Error, Result},
    model::{MediaItem, MediaKind, PlatformId, Post, PostKind},
};

const PLAY_API: &str = "https://api.amemv.com/aweme/v1/play/";
const PLAY_FALLBACK_API: &str = "https://www.iesdouyin.com/aweme/v1/play/";
const PLAY_RATIOS: &[&str] = &["default", "1080p", "720p", "540p", "480p"];
const MAX_MEDIA_URL_LEN: usize = 4096;
const TITLE_MAX_CHARS: usize = 100;

pub fn is_reviewed_media_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "api.amemv.com"
        || host == "www.iesdouyin.com"
        || host == "douyinpic.com"
        || host.ends_with(".douyinpic.com")
        || host == "douyinvod.com"
        || host.ends_with(".douyinvod.com")
        || host == "zjcdn.com"
        || host.ends_with(".zjcdn.com")
}

/// Parse the mobile share page HTML into a normalized post.
pub fn parse_share_page(html: &str, id: &str) -> Result<Post> {
    let root = extract_router_data(html).ok_or(Error::UpstreamChanged)?;
    let page = find_video_info(&root).ok_or(Error::UpstreamChanged)?;

    if let Some(filters) = page.get("filter_list").and_then(Value::as_array)
        && !filters.is_empty()
    {
        let message = filters
            .first()
            .map(filter_message)
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| "作品不可用".into());
        return Err(Error::ContentUnavailable(message));
    }

    let Some(item) = page
        .get("item_list")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .filter(|item| item.is_object() && !item.is_null())
    else {
        let status_code = page.get("status_code").and_then(Value::as_i64).unwrap_or(0);
        return Err(if status_code != 0 {
            Error::ContentUnavailable(format!("作品不可用 (status_code={status_code})"))
        } else {
            Error::NotFound
        });
    };

    let content = item
        .get("desc")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned();
    let author = item
        .get("author")
        .and_then(|author| author.get("nickname"))
        .and_then(Value::as_str)
        .filter(|nickname| !nickname.is_empty())
        .map(str::to_owned);
    let actual_id = item
        .get("aweme_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(id);

    let mut media = collect_images(item)?;
    if media.is_empty()
        && let Some(video) = item.get("video").filter(|value| value.is_object())
        && let Some(media_item) = video_media_item(video)
    {
        media.push(media_item);
    }
    dedupe_media(&mut media);
    if media.is_empty() {
        return Err(Error::MediaUnavailable);
    }

    let kind = classify_media(&media);
    let has_image = media
        .iter()
        .any(|item| matches!(item.kind, MediaKind::Image | MediaKind::LivePhoto));
    let raw_url = if has_image {
        format!("https://www.douyin.com/note/{actual_id}")
    } else {
        format!("https://www.douyin.com/video/{actual_id}")
    };

    Ok(Post {
        platform: PlatformId::Douyin,
        id: actual_id.to_owned(),
        kind,
        title: first_line(&content),
        content,
        raw_url,
        author,
        media,
    })
}

fn extract_router_data(html: &str) -> Option<Value> {
    let marker = html.find("window._ROUTER_DATA")?;
    let rest = &html[marker..];
    let brace = rest.find('{')?;
    let mut stream = serde_json::Deserializer::from_str(&rest[brace..]).into_iter::<Value>();
    stream.next()?.ok()
}

fn find_video_info(root: &Value) -> Option<&Value> {
    let loader = root.get("loaderData")?.as_object()?;
    loader
        .values()
        .filter_map(Value::as_object)
        .find_map(|page| page.get("videoInfoRes"))
}

fn filter_message(filter: &Value) -> String {
    let parts: Vec<&str> = ["filter_reason", "detail_msg", "notice", "reason", "msg"]
        .into_iter()
        .filter_map(|key| filter.get(key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect();
    if parts.is_empty() {
        "作品不可用".into()
    } else {
        parts.join(": ")
    }
}

fn collect_images(item: &Value) -> Result<Vec<MediaItem>> {
    if let Some(images) = item
        .get("images")
        .and_then(Value::as_array)
        .filter(|images| !images.is_empty())
    {
        return parse_image_list(images, false);
    }
    if let Some(images) = item
        .get("image_post_info")
        .and_then(|info| info.get("images"))
        .and_then(Value::as_array)
        .filter(|images| !images.is_empty())
    {
        return parse_image_list(images, true);
    }
    Ok(Vec::new())
}

fn parse_image_list(images: &[Value], display_image_wrapper: bool) -> Result<Vec<MediaItem>> {
    let base = base_url();
    let mut media = Vec::new();
    for image in images {
        let image_obj = if display_image_wrapper {
            image.get("display_image").unwrap_or(image)
        } else {
            image
        };
        let urls = normalized_urls(image_obj.get("url_list"), &base);
        let Some((primary, backups)) = split_primary(urls) else {
            continue;
        };
        let width = image_obj
            .get("width")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(u32::MAX as u64) as u32;
        let height = image_obj
            .get("height")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(u32::MAX as u64) as u32;

        if let Some(video) = image.get("video").filter(|value| value.is_object())
            && let Some(sources) = video_sources(video, &base)
        {
            media.push(MediaItem {
                kind: MediaKind::LivePhoto,
                url: primary,
                video_url: Some(sources.primary),
                audio_url: None,
                audio_backup_urls: Vec::new(),
                thumb_url: sources.cover,
                width: if width > 0 { width } else { sources.width },
                height: if height > 0 { height } else { sources.height },
                duration: sources.duration,
                backup_urls: backups,
            });
            continue;
        }

        media.push(MediaItem {
            kind: MediaKind::Image,
            url: primary,
            video_url: None,
            audio_url: None,
            audio_backup_urls: Vec::new(),
            thumb_url: None,
            width,
            height,
            duration: None,
            backup_urls: backups,
        });
    }
    Ok(media)
}

fn video_media_item(video: &Value) -> Option<MediaItem> {
    let base = base_url();
    let sources = video_sources(video, &base)?;
    Some(MediaItem::video(
        sources.primary,
        sources.cover,
        sources.width,
        sources.height,
        sources.duration,
        sources.backups,
    ))
}

struct VideoSources {
    primary: String,
    backups: Vec<String>,
    width: u32,
    height: u32,
    duration: Option<f64>,
    cover: Option<String>,
}

fn video_sources(video: &Value, base: &Url) -> Option<VideoSources> {
    let video_id = extract_video_id(video);
    let mut urls: Vec<String> = Vec::new();

    if let Some(video_id) = video_id.as_deref() {
        for ratio in PLAY_RATIOS {
            if let Some(url) = build_play_url(PLAY_API, video_id, ratio) {
                urls.push(url);
            }
        }
        if let Some(url) = build_play_url(PLAY_FALLBACK_API, video_id, "1080p") {
            urls.push(url);
        }
    }

    for raw in direct_play_urls(video) {
        if let Some(url) = normalize_media_url(&raw, base) {
            urls.push(url.to_string());
        }
    }
    dedupe_preserve_order(&mut urls);
    let primary = urls.first()?.clone();
    let backups = urls.into_iter().skip(1).collect();

    let width = video
        .get("width")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let height = video
        .get("height")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let duration_millis = video.get("duration").and_then(Value::as_u64).unwrap_or(0);
    let duration = (duration_millis > 0).then_some(duration_millis as f64 / 1000.0);
    let cover = normalized_urls(
        video.get("cover").and_then(|cover| cover.get("url_list")),
        base,
    )
    .into_iter()
    .next_back();

    Some(VideoSources {
        primary,
        backups,
        width,
        height,
        duration,
        cover,
    })
}

fn extract_video_id(video: &Value) -> Option<String> {
    if let Some(uri) = video
        .get("play_addr")
        .and_then(|addr| addr.get("uri"))
        .and_then(Value::as_str)
        .filter(|uri| !uri.is_empty())
    {
        return Some(uri.to_owned());
    }
    if let Some(urls) = video
        .get("play_addr")
        .and_then(|addr| addr.get("url_list"))
        .and_then(Value::as_array)
    {
        for raw in urls {
            if let Some(raw) = raw.as_str()
                && let Ok(url) = Url::parse(raw)
            {
                for (key, value) in url.query_pairs() {
                    if key == "video_id" && !value.is_empty() {
                        return Some(value.into_owned());
                    }
                }
            }
        }
    }
    if let Some(bit_rates) = video.get("bit_rate").and_then(Value::as_array) {
        for item in bit_rates {
            if let Some(uri) = item
                .get("play_addr")
                .and_then(|addr| addr.get("uri"))
                .and_then(Value::as_str)
                .filter(|uri| !uri.is_empty())
            {
                return Some(uri.to_owned());
            }
        }
    }
    None
}

fn direct_play_urls(video: &Value) -> Vec<String> {
    let mut raw_urls = Vec::new();
    let mut push_list = |list: Option<&Value>| {
        if let Some(items) = list.and_then(Value::as_array) {
            for raw in items {
                if let Some(raw) = raw.as_str() {
                    raw_urls.push(raw.to_owned());
                }
            }
        }
    };
    push_list(video.get("play_addr").and_then(|addr| addr.get("url_list")));
    if let Some(bit_rates) = video.get("bit_rate").and_then(Value::as_array) {
        for item in bit_rates {
            push_list(item.get("play_addr").and_then(|addr| addr.get("url_list")));
        }
    }
    raw_urls
        .into_iter()
        .filter(|raw| !raw.contains("/playwm/") && !raw.contains("aweme.snssdk.com"))
        .collect()
}

fn build_play_url(endpoint: &str, video_id: &str, ratio: &str) -> Option<String> {
    let mut url = Url::parse(endpoint).ok()?;
    url.query_pairs_mut()
        .append_pair("video_id", video_id)
        .append_pair("ratio", ratio)
        .append_pair("line", "0");
    Some(url.to_string())
}

fn normalized_urls(list: Option<&Value>, base: &Url) -> Vec<String> {
    let mut urls = Vec::new();
    if let Some(items) = list.and_then(Value::as_array) {
        for raw in items {
            let Some(raw) = raw.as_str() else {
                continue;
            };
            let Some(url) = normalize_media_url(raw, base) else {
                continue;
            };
            let text = url.to_string();
            if !urls.contains(&text) {
                urls.push(text);
            }
        }
    }
    urls
}

fn split_primary(mut urls: Vec<String>) -> Option<(String, Vec<String>)> {
    let primary = urls.pop()?;
    Some((primary, urls))
}

fn dedupe_preserve_order(values: &mut Vec<String>) {
    let mut seen = HashSet::new();
    values.retain(|value| seen.insert(value.clone()));
}

fn dedupe_media(media: &mut Vec<MediaItem>) {
    let mut seen = HashSet::new();
    media.retain(|item| {
        let key = match &item.video_url {
            Some(video_url) => format!("{}\n{video_url}", item.url),
            None => item.url.clone(),
        };
        seen.insert(key)
    });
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

fn base_url() -> Url {
    Url::parse("https://www.douyin.com/").expect("constant Douyin base URL must parse")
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
        tracing::debug!(host, "skipping unreviewed Douyin media host");
        return None;
    }
    Some(url)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_host_allowlist() {
        assert!(is_reviewed_media_host("p26-sign.douyinpic.com"));
        assert!(is_reviewed_media_host("v95-bjb-se-yz-cold.douyinvod.com"));
        assert!(is_reviewed_media_host("api.amemv.com"));
        assert!(!is_reviewed_media_host("api.amemv.com.evil.test"));
        assert!(!is_reviewed_media_host("evil.example.com"));
    }

    #[test]
    fn builds_play_urls() {
        let url = build_play_url(PLAY_API, "v0d00fg10000d6nstvvog65v8tcarnug", "1080p").unwrap();
        assert_eq!(
            url,
            "https://api.amemv.com/aweme/v1/play/?video_id=v0d00fg10000d6nstvvog65v8tcarnug&ratio=1080p&line=0"
        );
    }

    #[test]
    fn normalizes_media_urls() {
        let base = base_url();
        let url = normalize_media_url("//p26-sign.douyinpic.com/a.jpg", &base).unwrap();
        assert_eq!(url.as_str(), "https://p26-sign.douyinpic.com/a.jpg");
        assert!(normalize_media_url("https://evil.example.com/a.jpg", &base).is_none());
    }
}
