//! Map the Tieba thread API response into normalized posts.

use serde::{Deserialize, Deserializer};
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaSource, MediaSourceKind, ResolvedPost, VideoCodec},
    platforms::util::normalize_whitespace,
};

use super::hosts::REVIEWED_MEDIA_HOSTS;

const MAX_MEDIA_URL_LEN: usize = 4096;

/// Deserializes a sequence, treating an absent key or an explicit `null` as
/// empty. `#[serde(default)]` alone only covers the absent case, so a `null`
/// array would otherwise fail the whole payload.
fn empty_when_null<'de, D, T>(deserializer: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let value = Option::<Vec<T>>::deserialize(deserializer)?;
    Ok(value.unwrap_or_default())
}

/// Upstream error codes observed for a deleted or unavailable thread.
const NOT_FOUND_CODES: &[i64] = &[4, 273, 350_008];
/// Upstream throttling codes.
const RATE_LIMIT_CODES: &[i64] = &[5, 33, 34, 35, 220_034, 230_871, 500_010];

#[derive(Deserialize)]
struct ThreadResponse {
    #[serde(default)]
    error_code: i64,
    #[serde(default)]
    thread: Option<Thread>,
}

#[derive(Deserialize)]
struct Thread {
    #[serde(default)]
    origin_thread_info: Option<OriginThreadInfo>,
    #[serde(default)]
    video_info: Option<VideoInfo>,
}

#[derive(Deserialize)]
struct OriginThreadInfo {
    #[serde(default)]
    title: Option<String>,
    #[serde(default, deserialize_with = "empty_when_null")]
    content: Vec<ContentEntry>,
    #[serde(default, deserialize_with = "empty_when_null")]
    media: Vec<MediaEntry>,
}

#[derive(Deserialize)]
struct ContentEntry {
    #[serde(rename = "type", default)]
    kind: i64,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
struct MediaEntry {
    #[serde(default)]
    big_pic: Option<String>,
    #[serde(default)]
    small_pic: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
}

#[derive(Deserialize)]
struct VideoInfo {
    #[serde(default)]
    video_url: Option<String>,
    #[serde(default)]
    thumbnail_url: Option<String>,
    #[serde(default)]
    video_width: Option<u32>,
    #[serde(default)]
    video_height: Option<u32>,
}

struct ImageCandidate {
    url: Url,
    width: Option<u32>,
    height: Option<u32>,
}

pub(super) fn build_post(
    payload: &[u8],
    canonical_url: Url,
    post_id: String,
) -> Result<ResolvedPost> {
    let response: ThreadResponse =
        serde_json::from_slice(payload).map_err(|_| Error::UpstreamChanged)?;
    if response.error_code != 0 {
        return Err(map_error_code(response.error_code));
    }
    let thread = response.thread.ok_or(Error::UpstreamChanged)?;
    let origin = thread
        .origin_thread_info
        .as_ref()
        .ok_or(Error::UpstreamChanged)?;

    let title = origin.title.as_deref().and_then(normalize_whitespace);
    let content = content_text(&origin.content);
    let images = image_candidates(&origin.media);

    // A valid video wins over attached images.
    if let Some(video_info) = thread.video_info.as_ref()
        && let Some(video_url) = video_info.video_url.as_deref().and_then(reviewed_media_url)
    {
        let thumbnail = video_info
            .thumbnail_url
            .as_deref()
            .and_then(reviewed_media_url);
        let cover_url = thumbnail.or_else(|| images.first().map(|image| image.url.clone()));
        let source = MediaSource {
            url: video_url,
            codec: VideoCodec::Unknown,
            provenance: MediaSourceKind::Direct,
            width: nonzero(video_info.video_width),
            height: nonzero(video_info.video_height),
            size_hint: None,
            decode_key: None,
            label: None,
            bitrate_bps: None,
            duration_secs: None,
            thumb_url: None,
        };
        let post = ResolvedPost::new_video(
            PlatformId::Tieba,
            post_id,
            canonical_url,
            title,
            cover_url,
            source,
            Vec::new(),
        );
        return Ok(post.with_content(content));
    }

    if images.is_empty() {
        return ResolvedPost::new_text(PlatformId::Tieba, post_id, canonical_url, title, content);
    }
    let cover_url = images.first().map(|image| image.url.clone());
    let sources = images.into_iter().map(image_source).collect::<Vec<_>>();
    let post = ResolvedPost::new_image_set(
        PlatformId::Tieba,
        post_id,
        canonical_url,
        title,
        cover_url,
        sources,
    )?;
    Ok(post.with_content(content))
}

pub(super) fn map_error_code(code: i64) -> Error {
    if NOT_FOUND_CODES.contains(&code) {
        Error::NotFound
    } else if RATE_LIMIT_CODES.contains(&code) {
        Error::RateLimited
    } else {
        Error::UpstreamChanged
    }
}

fn content_text(entries: &[ContentEntry]) -> Option<String> {
    let text = entries
        .iter()
        .filter(|entry| entry.kind == 0)
        .filter_map(|entry| entry.text.as_deref())
        .collect::<Vec<_>>()
        .join("\n");
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn image_candidates(media: &[MediaEntry]) -> Vec<ImageCandidate> {
    let mut seen = std::collections::HashSet::new();
    let mut images = Vec::<ImageCandidate>::new();
    for entry in media {
        let Some(url) = entry
            .big_pic
            .as_deref()
            .and_then(reviewed_media_url)
            .or_else(|| entry.small_pic.as_deref().and_then(reviewed_media_url))
        else {
            continue;
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        images.push(ImageCandidate {
            url,
            width: nonzero(entry.width),
            height: nonzero(entry.height),
        });
    }
    images
}

/// Resolves a plain-HTTP or HTTPS media URL, drops unsafe schemes, and checks
/// the reviewed allowlist. Only the host is logged; signed URLs stay private.
fn reviewed_media_url(raw: &str) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_MEDIA_URL_LEN {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("data:") || lower.starts_with("javascript:") {
        return None;
    }

    let mut url = Url::parse(raw).ok()?;
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    url.set_fragment(None);
    if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
        return None;
    }
    if !is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS) {
        if let Some(host) = url.host_str() {
            tracing::debug!(host, "skipping unreviewed Tieba media host");
        }
        return None;
    }
    Some(url)
}

fn image_source(image: ImageCandidate) -> MediaSource {
    MediaSource {
        url: image.url,
        codec: VideoCodec::Unknown,
        provenance: MediaSourceKind::Direct,
        width: image.width,
        height: image.height,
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
