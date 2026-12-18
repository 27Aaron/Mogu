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
    #[serde(default, deserialize_with = "empty_when_null")]
    playback_list: Vec<Playback>,
    #[serde(default)]
    mp4_hd_url: Option<String>,
    #[serde(default)]
    mp4_sd_url: Option<String>,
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
    #[serde(default, deserialize_with = "empty_when_null")]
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

    let full_text = status
        .text_raw
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let title = full_text.as_deref().and_then(first_non_empty_line);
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
        if full_text.is_some() && !has_media(media_source) {
            return ResolvedPost::new_text(
                PlatformId::Weibo,
                post_id,
                canonical_url,
                title,
                full_text,
            );
        }
        return Err(Error::MediaUnavailable);
    }
    let post = finish_post(
        PlatformId::Weibo,
        post_id,
        canonical_url,
        title,
        cover_url,
        media,
    )?;
    Ok(post.with_content(full_text))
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
    let cover_url = play
        .cover_image
        .as_deref()
        .and_then(|raw| reviewed_media_url(raw, &canonical_url));
    let mut sources = tv_video_sources(play.urls.as_ref(), &canonical_url).into_iter();
    let source = sources.next().ok_or(Error::MediaUnavailable)?;
    Ok(ResolvedPost::new_video(
        PlatformId::Weibo,
        post_id,
        canonical_url,
        title,
        cover_url,
        source,
        sources.collect(),
    ))
}

/// Builds one source per reviewed quality in upstream order. The quality key
/// becomes the label and every later source is a fallback, so an unreviewed
/// top entry no longer hides the reviewed ones behind it.
fn tv_video_sources(urls: Option<&OrderedMap<String>>, base: &Url) -> Vec<MediaSource> {
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    for (label, raw) in urls.into_iter().flat_map(|urls| urls.iter()) {
        let Some(url) = reviewed_media_url(raw, base) else {
            continue;
        };
        let mut source = video_source(url, None, None, None, None);
        source.label = Some(label.to_owned());
        push_unique_source(&mut sources, &mut seen, source);
    }
    sources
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
    let has_special = media.iter().any(|item| {
        matches!(
            item,
            MediaItem::Animation { .. } | MediaItem::LivePhoto { .. }
        )
    });
    let video_count = media
        .iter()
        .filter(|item| matches!(item, MediaItem::Video { .. }))
        .count();
    if has_special {
        return ResolvedPost::new_mixed(platform, post_id, canonical_url, title, cover_url, media);
    }
    match (has_video, has_image) {
        (true, true) => {
            ResolvedPost::new_mixed(platform, post_id, canonical_url, title, cover_url, media)
        }
        // Each video item is a distinct clip (for example a GIF or live photo),
        // not a quality variant of the first one, so they stay independent.
        (true, false) if video_count > 1 => {
            ResolvedPost::new_mixed(platform, post_id, canonical_url, title, cover_url, media)
        }
        (true, false) => {
            let (primary, fallbacks) = media
                .into_iter()
                .find_map(|item| match item {
                    MediaItem::Video { primary, fallbacks } => Some((primary, fallbacks)),
                    _ => None,
                })
                .ok_or(Error::MediaUnavailable)?;
            Ok(ResolvedPost::new_video(
                platform,
                post_id,
                canonical_url,
                title,
                cover_url,
                primary,
                fallbacks,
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
            Some("livephoto") => {
                if let Some(video) = data
                    .video
                    .as_deref()
                    .and_then(|raw| reviewed_media_url(raw, base))
                {
                    let w = data.largest.as_ref().and_then(|pic| pic.width);
                    let h = data.largest.as_ref().and_then(|pic| pic.height);
                    let still = pic_image_url(data.largest.as_ref(), data.thumbnail.as_ref(), base);
                    let cover = still.clone().or_else(|| {
                        pic_cover(data.largest.as_ref(), data.thumbnail.as_ref(), base)
                    });
                    let video_src = video_source(video, w, h, None, None);
                    let item = if let Some(still_url) = still {
                        MediaItem::live_photo(image_source(still_url, w, h), video_src)
                    } else {
                        MediaItem::Video {
                            primary: video_src,
                            fallbacks: Vec::new(),
                        }
                    };
                    Some((item, cover))
                } else {
                    mix_photo_item(data, base)
                }
            }
            Some("gif") => {
                if let Some(video) = data
                    .video
                    .as_deref()
                    .and_then(|raw| reviewed_media_url(raw, base))
                {
                    let cover = pic_cover(data.largest.as_ref(), data.thumbnail.as_ref(), base);
                    Some((
                        MediaItem::Animation {
                            source: video_source(
                                video,
                                data.largest.as_ref().and_then(|pic| pic.width),
                                data.largest.as_ref().and_then(|pic| pic.height),
                                None,
                                None,
                            ),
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
        let w = info.largest.as_ref().and_then(|pic| pic.width);
        let h = info.largest.as_ref().and_then(|pic| pic.height);
        let still = pic_image_url(info.largest.as_ref(), info.thumbnail.as_ref(), base);
        if cover_url.is_none() {
            *cover_url = cover.or_else(|| still.clone());
        }
        let video_src = video_source(video, w, h, None, None);
        if kind == "livephoto"
            && let Some(still_url) = still
        {
            return Ok(Some(MediaItem::live_photo(
                image_source(still_url, w, h),
                video_src,
            )));
        }
        if kind == "gif" {
            return Ok(Some(MediaItem::Animation { source: video_src }));
        }
        return Ok(Some(MediaItem::Video {
            primary: video_src,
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
    let Some(item) = page_video_item(media_info, base) else {
        return Ok((Vec::new(), None));
    };
    let cover_url = page
        .page_pic
        .as_deref()
        .and_then(|raw| reviewed_media_url(raw, base));
    Ok((vec![item], cover_url))
}

fn mix_video_item(data: &MixData, base: &Url) -> Option<(MediaItem, Option<Url>)> {
    let media_info = data.media_info.as_ref()?;
    let item = page_video_item(media_info, base)?;
    let cover = data
        .page_pic
        .as_deref()
        .and_then(|raw| reviewed_media_url(raw, base));
    Some((item, cover))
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

/// Builds one video item from every reviewed candidate: each `playback_list`
/// entry in upstream order, then the HD and SD MP4 URLs. The first reviewed
/// candidate is the primary source and the rest stay in order as fallbacks.
fn page_video_item(media_info: &MediaInfo, base: &Url) -> Option<MediaItem> {
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    for playback in &media_info.playback_list {
        let Some(play_info) = playback.play_info.as_ref() else {
            continue;
        };
        let Some(url) = play_info
            .url
            .as_deref()
            .and_then(|raw| reviewed_media_url(raw, base))
        else {
            continue;
        };
        // Only the entry's own byte count is a file length. `prefetch_size`
        // is a constant player read-ahead chunk, so it is deliberately not
        // parsed: a wrong hint would skip the Content-Length probe and break
        // local-file reuse.
        push_unique_source(
            &mut sources,
            &mut seen,
            video_source(
                url,
                play_info.width,
                play_info.height,
                play_info.bitrate,
                play_info.size,
            ),
        );
    }
    for raw in [
        media_info.mp4_hd_url.as_deref(),
        media_info.mp4_sd_url.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let Some(url) = reviewed_media_url(raw, base) else {
            continue;
        };
        push_unique_source(
            &mut sources,
            &mut seen,
            video_source(url, None, None, None, None),
        );
    }
    let mut sources = sources.into_iter();
    let primary = sources.next()?;
    Some(MediaItem::Video {
        primary,
        fallbacks: sources.collect(),
    })
}

/// Appends `source` unless the same URL was already collected.
fn push_unique_source(
    sources: &mut Vec<MediaSource>,
    seen: &mut HashSet<Url>,
    source: MediaSource,
) {
    if seen.insert(source.url.clone()) {
        sources.push(source);
    }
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
        MediaItem::Image { source }
        | MediaItem::Audio { source }
        | MediaItem::Animation { source } => &source.url,
        MediaItem::LivePhoto { image, .. } => &image.url,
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
