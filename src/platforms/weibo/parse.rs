//! Map Weibo API responses into normalized posts.

use std::{collections::HashSet, fmt, marker::PhantomData};

use scraper::Html;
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
};

use super::hosts::REVIEWED_MEDIA_HOSTS;

const MAX_MEDIA_URL_LEN: usize = 4096;
const TV_SUCCESS_CODE: &str = "100000";

/// Map preserving the upstream object order.
struct OrderedMap<T>(Vec<(String, T)>);

impl<T> OrderedMap<T> {
    fn get(&self, key: &str) -> Option<&T> {
        self.0
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, value)| value)
    }

    fn iter(&self) -> impl Iterator<Item = &(String, T)> {
        self.0.iter()
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'de, T> Deserialize<'de> for OrderedMap<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct MapVisitor<T>(PhantomData<T>);

        impl<'de, T> Visitor<'de> for MapVisitor<T>
        where
            T: Deserialize<'de>,
        {
            type Value = OrderedMap<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map")
            }

            fn visit_map<A>(self, mut map: A) -> std::result::Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut entries = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, T>()? {
                    entries.push((key, value));
                }
                Ok(OrderedMap(entries))
            }
        }

        deserializer.deserialize_map(MapVisitor(PhantomData))
    }
}

#[derive(Deserialize)]
struct StatusResponse {
    #[serde(default)]
    ok: Option<i64>,
    #[serde(default)]
    error_code: Option<i64>,
    #[serde(default)]
    text_raw: Option<String>,
    #[serde(default)]
    pic_infos: Option<OrderedMap<PicInfo>>,
    #[serde(default)]
    pic_ids: Option<Vec<String>>,
    #[serde(default)]
    page_info: Option<PageInfo>,
    #[serde(default)]
    mix_media_info: Option<MixMediaInfo>,
    #[serde(default)]
    retweeted_status: Option<Box<StatusResponse>>,
}

#[derive(Deserialize)]
struct PicInfo {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    largest: Option<Pic>,
    #[serde(default)]
    thumbnail: Option<Pic>,
    #[serde(default)]
    video: Option<String>,
}

#[derive(Deserialize)]
struct Pic {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
}

#[derive(Deserialize)]
struct PageInfo {
    #[serde(default)]
    object_type: Option<String>,
    #[serde(default)]
    page_pic: Option<String>,
    #[serde(default)]
    media_info: Option<MediaInfo>,
}

#[derive(Deserialize)]
struct MediaInfo {
    #[serde(default)]
    playback_list: Vec<Playback>,
    #[serde(default)]
    mp4_hd_url: Option<String>,
    #[serde(default)]
    mp4_sd_url: Option<String>,
    #[serde(default)]
    prefetch_size: Option<u64>,
}

#[derive(Deserialize)]
struct Playback {
    #[serde(default)]
    play_info: Option<PlayInfo>,
}

#[derive(Deserialize)]
struct PlayInfo {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    bitrate: Option<u64>,
    #[serde(default)]
    size: Option<u64>,
}

#[derive(Deserialize)]
struct MixMediaInfo {
    #[serde(default)]
    items: Vec<MixItem>,
}

#[derive(Deserialize)]
struct MixItem {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    data: Option<MixData>,
}

#[derive(Deserialize)]
struct MixData {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    largest: Option<Pic>,
    #[serde(default)]
    thumbnail: Option<Pic>,
    #[serde(default)]
    video: Option<String>,
    #[serde(default)]
    object_type: Option<String>,
    #[serde(default)]
    page_pic: Option<String>,
    #[serde(default)]
    media_info: Option<MediaInfo>,
}

#[derive(Deserialize)]
struct TvResponse {
    #[serde(default)]
    code: Option<Value>,
    #[serde(default)]
    data: Option<TvData>,
}

#[derive(Deserialize)]
struct TvData {
    #[serde(rename = "Component_Play_Playinfo", default)]
    play: Option<TvPlay>,
}

#[derive(Deserialize)]
struct TvPlay {
    #[serde(default)]
    urls: Option<OrderedMap<String>>,
    #[serde(default)]
    cover_image: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

pub(super) fn build_status(
    payload: &[u8],
    canonical_url: Url,
    post_id: String,
) -> Result<ResolvedPost> {
    let status: StatusResponse =
        serde_json::from_slice(payload).map_err(|_| Error::UpstreamChanged)?;
    if status.ok == Some(0) {
        return Err(Error::NotFound);
    }
    if status.ok.is_none()
        && status.error_code.is_none()
        && status.text_raw.is_none()
        && !has_media(&status)
        && status.retweeted_status.is_none()
    {
        return Err(Error::UpstreamChanged);
    }

    let title = status.text_raw.as_deref().and_then(first_non_empty_line);
    let media_source = if has_media(&status) {
        &status
    } else if let Some(retweeted) = status.retweeted_status.as_deref() {
        if has_media(retweeted) {
            retweeted
        } else {
            &status
        }
    } else {
        &status
    };
    let (media, cover_url) = collect_status_media(media_source, &canonical_url)?;
    if media.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    finish_post(
        PlatformId::Weibo,
        post_id,
        canonical_url,
        title,
        cover_url,
        media,
    )
}

pub(super) fn build_tv(
    payload: &[u8],
    canonical_url: Url,
    post_id: String,
) -> Result<ResolvedPost> {
    let response: TvResponse =
        serde_json::from_slice(payload).map_err(|_| Error::UpstreamChanged)?;
    let code = response.code.as_ref().ok_or(Error::UpstreamChanged)?;
    if code.as_str() != Some(TV_SUCCESS_CODE) && code.as_i64() != Some(100_000) {
        return Err(Error::NotFound);
    }
    let data = response.data.ok_or(Error::UpstreamChanged)?;
    let play = data.play.ok_or(Error::NotFound)?;
    let title = play
        .text
        .as_deref()
        .map(strip_html_fragment)
        .and_then(|text| first_non_empty_line(&text));
    let video_url = play
        .urls
        .as_ref()
        .and_then(|urls| urls.iter().next())
        .map(|(_, url)| url.as_str())
        .and_then(|raw| reviewed_media_url(raw, &canonical_url))
        .ok_or(Error::MediaUnavailable)?;
    let cover_url = play
        .cover_image
        .as_deref()
        .and_then(|raw| reviewed_media_url(raw, &canonical_url));
    let source = video_source(video_url, None, None, None, None);
    Ok(ResolvedPost::new_video(
        PlatformId::Weibo,
        post_id,
        canonical_url,
        title,
        cover_url,
        source,
        Vec::new(),
    ))
}

fn finish_post(
    platform: PlatformId,
    post_id: String,
    canonical_url: Url,
    title: Option<String>,
    cover_url: Option<Url>,
    media: Vec<MediaItem>,
) -> Result<ResolvedPost> {
    let has_video = media
        .iter()
        .any(|item| matches!(item, MediaItem::Video { .. }));
    let has_image = media
        .iter()
        .any(|item| matches!(item, MediaItem::Image { .. }));
    match (has_video, has_image) {
        (true, true) => {
            ResolvedPost::new_mixed(platform, post_id, canonical_url, title, cover_url, media)
        }
        (true, false) => {
            let mut sources = media
                .into_iter()
                .filter_map(|item| match item {
                    MediaItem::Video { primary, .. } => Some(primary),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let primary = sources.remove(0);
            Ok(ResolvedPost::new_video(
                platform,
                post_id,
                canonical_url,
                title,
                cover_url,
                primary,
                sources,
            ))
        }
        (false, true) => {
            let sources = media
                .into_iter()
                .filter_map(|item| match item {
                    MediaItem::Image { source } => Some(source),
                    _ => None,
                })
                .collect::<Vec<_>>();
            ResolvedPost::new_image_set(platform, post_id, canonical_url, title, cover_url, sources)
        }
        (false, false) => Err(Error::MediaUnavailable),
    }
}

fn has_media(status: &StatusResponse) -> bool {
    status
        .mix_media_info
        .as_ref()
        .is_some_and(|mix| !mix.items.is_empty())
        || status
            .pic_infos
            .as_ref()
            .is_some_and(|infos| !infos.is_empty())
        || status
            .page_info
            .as_ref()
            .is_some_and(|page| page.object_type.as_deref() == Some("video"))
}

fn collect_status_media(
    status: &StatusResponse,
    base: &Url,
) -> Result<(Vec<MediaItem>, Option<Url>)> {
    if let Some(mix) = status
        .mix_media_info
        .as_ref()
        .filter(|mix| !mix.items.is_empty())
    {
        return collect_mix_media(&mix.items, base);
    }
    if let Some(infos) = status.pic_infos.as_ref().filter(|infos| !infos.is_empty()) {
        return collect_pic_media(status, infos, base);
    }
    if let Some(page) = status
        .page_info
        .as_ref()
        .filter(|page| page.object_type.as_deref() == Some("video"))
    {
        return collect_page_video(page, base);
    }
    Ok((Vec::new(), None))
}

fn collect_pic_media(
    status: &StatusResponse,
    infos: &OrderedMap<PicInfo>,
    base: &Url,
) -> Result<(Vec<MediaItem>, Option<Url>)> {
    let mut media = Vec::new();
    let mut cover_url = None;
    let mut seen = HashSet::new();
    let mut seen_ids = HashSet::new();
    let mut ordered = Vec::new();
    if let Some(ids) = &status.pic_ids {
        for id in ids {
            if !seen_ids.insert(id.as_str()) {
                continue;
            }
            if let Some(info) = infos.get(id) {
                ordered.push(info);
            }
        }
    }
    if ordered.is_empty() {
        ordered.extend(infos.iter().map(|(_, info)| info));
    }
    for info in ordered {
        if let Some(item) = pic_media_item(info, base, &mut cover_url)? {
            push_unique(&mut media, &mut seen, item);
        }
    }
    Ok((media, cover_url))
}

fn collect_mix_media(items: &[MixItem], base: &Url) -> Result<(Vec<MediaItem>, Option<Url>)> {
    let mut media = Vec::new();
    let mut cover_url = None;
    let mut seen = HashSet::new();
    for item in items {
        let Some(data) = item.data.as_ref() else {
            return Err(Error::UpstreamChanged);
        };
        let kind = item
            .kind
            .as_deref()
            .or(data.kind.as_deref())
            .or(data.object_type.as_deref());
        let mapped = match kind {
            Some("video") => mix_video_item(data, base),
            Some("pic" | "photo") => mix_photo_item(data, base),
            Some("livephoto" | "gif") => {
                if let Some(video) = data
                    .video
                    .as_deref()
                    .and_then(|raw| reviewed_media_url(raw, base))
                {
                    let cover = pic_cover(data.largest.as_ref(), data.thumbnail.as_ref(), base);
                    Some((
                        MediaItem::Video {
                            primary: video_source(
                                video,
                                data.largest.as_ref().and_then(|pic| pic.width),
                                data.largest.as_ref().and_then(|pic| pic.height),
                                None,
                                None,
                            ),
                            fallbacks: Vec::new(),
                        },
                        cover,
                    ))
                } else {
                    mix_photo_item(data, base)
                }
            }
            _ => None,
        };
        let Some((item, item_cover)) = mapped else {
            continue;
        };
        if cover_url.is_none() {
            cover_url = item_cover;
        }
        push_unique(&mut media, &mut seen, item);
    }
    Ok((media, cover_url))
}

fn pic_media_item(
    info: &PicInfo,
    base: &Url,
    cover_url: &mut Option<Url>,
) -> Result<Option<MediaItem>> {
    let kind = info.kind.as_deref().unwrap_or("pic");
    let cover = pic_cover(info.largest.as_ref(), info.thumbnail.as_ref(), base);
    if matches!(kind, "livephoto" | "gif" | "video")
        && let Some(video) = info
            .video
            .as_deref()
            .and_then(|raw| reviewed_media_url(raw, base))
    {
        if cover_url.is_none() {
            *cover_url = cover;
        }
        return Ok(Some(MediaItem::Video {
            primary: video_source(
                video,
                info.largest.as_ref().and_then(|pic| pic.width),
                info.largest.as_ref().and_then(|pic| pic.height),
                None,
                None,
            ),
            fallbacks: Vec::new(),
        }));
    }
    let Some(raw) = info
        .largest
        .as_ref()
        .and_then(|pic| pic.url.as_deref())
        .or_else(|| info.thumbnail.as_ref().and_then(|pic| pic.url.as_deref()))
    else {
        return Err(Error::UpstreamChanged);
    };
    let Some(image) = reviewed_media_url(raw, base) else {
        return Ok(None);
    };
    if cover_url.is_none() {
        *cover_url = Some(image.clone());
    }
    Ok(Some(MediaItem::Image {
        source: image_source(
            image,
            info.largest.as_ref().and_then(|pic| pic.width),
            info.largest.as_ref().and_then(|pic| pic.height),
        ),
    }))
}

fn collect_page_video(page: &PageInfo, base: &Url) -> Result<(Vec<MediaItem>, Option<Url>)> {
    let Some(media_info) = page.media_info.as_ref() else {
        return Err(Error::UpstreamChanged);
    };
    let Some(source) = page_video_source(media_info, base) else {
        return Ok((Vec::new(), None));
    };
    let cover_url = page
        .page_pic
        .as_deref()
        .and_then(|raw| reviewed_media_url(raw, base));
    Ok((
        vec![MediaItem::Video {
            primary: source,
            fallbacks: Vec::new(),
        }],
        cover_url,
    ))
}

fn mix_video_item(data: &MixData, base: &Url) -> Option<(MediaItem, Option<Url>)> {
    let media_info = data.media_info.as_ref()?;
    let source = page_video_source(media_info, base)?;
    let cover = data
        .page_pic
        .as_deref()
        .and_then(|raw| reviewed_media_url(raw, base));
    Some((
        MediaItem::Video {
            primary: source,
            fallbacks: Vec::new(),
        },
        cover,
    ))
}

fn mix_photo_item(data: &MixData, base: &Url) -> Option<(MediaItem, Option<Url>)> {
    let image = pic_image_url(data.largest.as_ref(), data.thumbnail.as_ref(), base)?;
    let cover = Some(image.clone());
    Some((
        MediaItem::Image {
            source: image_source(
                image,
                data.largest.as_ref().and_then(|pic| pic.width),
                data.largest.as_ref().and_then(|pic| pic.height),
            ),
        },
        cover,
    ))
}

fn page_video_source(media_info: &MediaInfo, base: &Url) -> Option<MediaSource> {
    if let Some(play_info) = media_info
        .playback_list
        .first()
        .and_then(|playback| playback.play_info.as_ref())
    {
        let url = play_info
            .url
            .as_deref()
            .and_then(|raw| reviewed_media_url(raw, base))?;
        return Some(video_source(
            url,
            play_info.width,
            play_info.height,
            play_info.bitrate,
            play_info.size.or(media_info.prefetch_size),
        ));
    }
    let url = media_info
        .mp4_hd_url
        .as_deref()
        .or(media_info.mp4_sd_url.as_deref())
        .and_then(|raw| reviewed_media_url(raw, base))?;
    Some(video_source(
        url,
        None,
        None,
        None,
        media_info.prefetch_size,
    ))
}

fn video_source(
    url: Url,
    width: Option<u32>,
    height: Option<u32>,
    bitrate_bps: Option<u64>,
    size_hint: Option<u64>,
) -> MediaSource {
    MediaSource {
        url,
        codec: VideoCodec::Unknown,
        provenance: MediaSourceKind::Direct,
        width: nonzero(width),
        height: nonzero(height),
        size_hint,
        decode_key: None,
        label: None,
        bitrate_bps,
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
    }
}

fn pic_cover(largest: Option<&Pic>, thumbnail: Option<&Pic>, base: &Url) -> Option<Url> {
    thumbnail
        .and_then(|pic| pic.url.as_deref())
        .and_then(|raw| reviewed_media_url(raw, base))
        .or_else(|| {
            largest
                .and_then(|pic| pic.url.as_deref())
                .and_then(|raw| reviewed_media_url(raw, base))
        })
}

fn pic_image_url(largest: Option<&Pic>, thumbnail: Option<&Pic>, base: &Url) -> Option<Url> {
    largest
        .and_then(|pic| pic.url.as_deref())
        .and_then(|raw| reviewed_media_url(raw, base))
        .or_else(|| pic_cover(largest, thumbnail, base))
}

fn push_unique(media: &mut Vec<MediaItem>, seen: &mut HashSet<Url>, item: MediaItem) {
    let url = match &item {
        MediaItem::Video { primary, .. } => &primary.url,
        MediaItem::Image { source } => &source.url,
        MediaItem::Audio { source } => &source.url,
    };
    if seen.insert(url.clone()) {
        media.push(item);
    }
}

fn nonzero(value: Option<u32>) -> Option<u32> {
    value.filter(|value| *value > 0)
}

fn first_non_empty_line(raw: &str) -> Option<String> {
    raw.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn strip_html_fragment(raw: &str) -> String {
    Html::parse_fragment(raw)
        .root_element()
        .text()
        .collect::<Vec<_>>()
        .join("")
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
            tracing::debug!(host, "skipping unreviewed Weibo media host");
        }
        return None;
    }
    Some(url)
}
