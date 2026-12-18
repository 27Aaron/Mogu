//! Map the Zuiyou share API response into normalized posts.

use std::{collections::HashSet, fmt};

use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost, VideoCodec},
    platforms::util::normalize_whitespace,
};

use super::hosts::REVIEWED_MEDIA_HOSTS;

const MAX_MEDIA_URL_LEN: usize = 4096;
/// Upstream `ret` value for a missing or deleted post.
const NOT_FOUND_RET: i64 = -18;
/// Image variants in order of preference.
const IMAGE_VARIANTS: [&str; 4] = ["origin", "origin_webp", "540", "360"];

#[derive(Deserialize)]
struct ShareResponse {
    #[serde(default)]
    ret: i64,
    #[serde(default)]
    data: Option<ShareData>,
}

#[derive(Deserialize)]
struct ShareData {
    #[serde(default)]
    post: Option<Post>,
}

#[derive(Deserialize)]
struct Post {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    imgs: Option<Vec<Img>>,
    #[serde(default)]
    videos: Option<OrderedVideos>,
}

#[derive(Deserialize)]
struct Img {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    video: Option<Value>,
    #[serde(default)]
    urls: Option<Value>,
    #[serde(default)]
    w: Option<u32>,
    #[serde(default)]
    h: Option<u32>,
}

#[derive(Deserialize)]
struct VideoEntry {
    #[serde(default)]
    url: Option<String>,
}

/// Keeps the upstream object order so video-only posts stay in source order.
#[derive(Default)]
struct OrderedVideos(Vec<(String, VideoEntry)>);

impl OrderedVideos {
    fn get(&self, key: &str) -> Option<&VideoEntry> {
        self.0
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, entry)| entry)
    }

    fn iter(&self) -> impl Iterator<Item = &(String, VideoEntry)> {
        self.0.iter()
    }
}

impl<'de> Deserialize<'de> for OrderedVideos {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct VideosVisitor;

        impl<'de> Visitor<'de> for VideosVisitor {
            type Value = OrderedVideos;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map of video entries")
            }

            fn visit_map<A>(self, mut map: A) -> std::result::Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut entries = Vec::new();
                while let Some((key, entry)) = map.next_entry::<String, VideoEntry>()? {
                    entries.push((key, entry));
                }
                Ok(OrderedVideos(entries))
            }

            fn visit_none<E>(self) -> std::result::Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(OrderedVideos::default())
            }

            fn visit_unit<E>(self) -> std::result::Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(OrderedVideos::default())
            }
        }

        deserializer.deserialize_map(VideosVisitor)
    }
}

pub(super) fn build_post(payload: &[u8], canonical_url: Url, pid: String) -> Result<ResolvedPost> {
    let response: ShareResponse =
        serde_json::from_slice(payload).map_err(|_| Error::UpstreamChanged)?;
    let Some(post) = response.data.and_then(|data| data.post) else {
        return Err(if response.ret == NOT_FOUND_RET {
            Error::NotFound
        } else {
            Error::UpstreamChanged
        });
    };
    let imgs = post.imgs.as_deref().unwrap_or(&[]);
    let videos = post.videos.as_ref();
    if post.imgs.is_none() && videos.is_none() {
        return Err(Error::UpstreamChanged);
    }
    let full_content = post
        .content
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let title = post.content.as_deref().and_then(normalize_whitespace);

    let mut media = Vec::<MediaItem>::new();
    let mut cover_url = None;
    let mut seen_images = HashSet::new();
    let mut seen_videos = HashSet::new();
    // A malformed entry is skipped like an unreviewed one. It only fails the
    // post when no usable media is left.
    let mut malformed = false;

    for img in imgs {
        let raw_image = image_url_from_urls(img.urls.as_ref());
        let image_url = raw_image.and_then(|raw| reviewed_media_url(raw, &canonical_url));
        if is_video_marker(img.video.as_ref()) {
            let raw = img
                .id
                .as_ref()
                .and_then(json_id_string)
                .and_then(|id| videos.and_then(|videos| videos.get(&id)))
                .and_then(|entry| entry.url.as_deref());
            let Some(raw) = raw else {
                malformed = true;
                continue;
            };
            let Some(url) = reviewed_media_url(raw, &canonical_url) else {
                continue;
            };
            if !seen_videos.insert(url.clone()) {
                continue;
            }
            if cover_url.is_none() {
                cover_url = image_url;
            }
            media.push(MediaItem::Video {
                primary: video_source(url),
                fallbacks: Vec::new(),
            });
        } else {
            let Some(raw) = raw_image else {
                malformed = true;
                continue;
            };
            let Some(url) = reviewed_media_url(raw, &canonical_url) else {
                continue;
            };
            if !seen_images.insert(url.clone()) {
                continue;
            }
            if cover_url.is_none() {
                cover_url = Some(url.clone());
            }
            media.push(MediaItem::Image {
                source: image_source(url, img.w, img.h),
            });
        }
    }

    if media.is_empty()
        && let Some(videos) = videos
    {
        for (_, entry) in videos.iter() {
            let Some(raw) = entry.url.as_deref() else {
                malformed = true;
                continue;
            };
            let Some(url) = reviewed_media_url(raw, &canonical_url) else {
                continue;
            };
            if !seen_videos.insert(url.clone()) {
                continue;
            }
            media.push(MediaItem::Video {
                primary: video_source(url),
                fallbacks: Vec::new(),
            });
        }
    }
    let had_raw_media = !imgs.is_empty() || videos.is_some_and(|v| v.iter().next().is_some());
    if media.is_empty() {
        if !malformed && !had_raw_media && full_content.is_some() {
            return ResolvedPost::new_text(
                PlatformId::Zuiyou,
                pid,
                canonical_url,
                title,
                full_content,
            );
        }
        return Err(if malformed {
            Error::UpstreamChanged
        } else {
            Error::MediaUnavailable
        });
    }

    let has_video = media
        .iter()
        .any(|item| matches!(item, MediaItem::Video { .. }));
    let has_image = media
        .iter()
        .any(|item| matches!(item, MediaItem::Image { .. }));
    let post = match (has_video, has_image) {
        (true, true) => ResolvedPost::new_mixed(
            PlatformId::Zuiyou,
            pid,
            canonical_url,
            title,
            cover_url,
            media,
        )?,
        // Every item is a distinct video, i.e. a separate file. Only a post
        // with exactly one video is a plain video post.
        (true, false) => match media.as_slice() {
            [MediaItem::Video { primary, .. }] => ResolvedPost::new_video(
                PlatformId::Zuiyou,
                pid,
                canonical_url,
                title,
                cover_url,
                primary.clone(),
                Vec::new(),
            ),
            _ => ResolvedPost::new_mixed(
                PlatformId::Zuiyou,
                pid,
                canonical_url,
                title,
                cover_url,
                media,
            )?,
        },
        (false, true) => {
            let sources = media
                .into_iter()
                .filter_map(image_media_source)
                .collect::<Vec<_>>();
            ResolvedPost::new_image_set(
                PlatformId::Zuiyou,
                pid,
                canonical_url,
                title,
                cover_url,
                sources,
            )?
        }
        (false, false) => return Err(Error::MediaUnavailable),
    };
    Ok(post.with_content(full_content))
}

fn image_url_from_urls(urls: Option<&Value>) -> Option<&str> {
    let urls = urls?;
    for key in IMAGE_VARIANTS {
        if let Some(url) = urls.get(key).and_then(first_download_url) {
            return Some(url);
        }
    }
    urls.as_object()?.values().find_map(first_download_url)
}

fn first_download_url(value: &Value) -> Option<&str> {
    value.get("urls")?.as_array()?.first()?.as_str()
}

fn json_id_string(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => {
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_owned())
        }
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn is_video_marker(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_i64() != Some(0),
        Some(Value::String(value)) => !value.is_empty() && value != "0",
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}

fn image_media_source(item: MediaItem) -> Option<MediaSource> {
    match item {
        MediaItem::Image { source } => Some(source),
        _ => None,
    }
}

/// Resolves protocol-relative or plain-HTTP media URLs, upgrades HTTP, and
/// checks the reviewed allowlist. Only the host is logged.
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
            tracing::debug!(host, "skipping unreviewed Zuiyou media host");
        }
        return None;
    }
    Some(url)
}

fn video_source(url: Url) -> MediaSource {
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

fn image_source(url: Url, width: Option<u32>, height: Option<u32>) -> MediaSource {
    MediaSource {
        url,
        codec: VideoCodec::Unknown,
        provenance: MediaSourceKind::Direct,
        width: nonzero(width),
        height: nonzero(height),
        size_hint: None,
        decode_key: None,
        label: None,
        bitrate_bps: None,
        duration_secs: None,
        thumb_url: None,
    }
}

fn nonzero(value: Option<u32>) -> Option<u32> {
    value.filter(|value| *value > 0)
}
