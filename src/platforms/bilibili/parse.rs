//! Map Bilibili API payloads into the shared media model.

use std::collections::HashSet;

use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::{YtDlpInfo, host::is_reviewed_https_url},
    model::{MediaItem, MediaSource, MediaSourceKind, ResolvedPost, VideoCodec},
};

use super::{
    BilibiliResolver, REVIEWED_MEDIA_HOSTS,
    share::{VideoId, is_valid_bvid},
};

pub(super) async fn build_post_from_view(
    id: &VideoId,
    view: &Value,
    page: Option<usize>,
    resolver: &BilibiliResolver,
) -> Result<ResolvedPost> {
    let bvid = canonical_bvid(id, view)?;
    let aid = view.get("aid").and_then(Value::as_u64);
    let title = title_from_view(view);
    let cover_url = cover_from_view(view);
    let cid = cid_from_view(view, page)?;

    let sources = resolver.request_play_sources(&bvid, cid).await?;
    let mut post = build_post_from_data(&bvid, aid, title, cover_url, page, sources)?;
    post.content = desc_from_view(view);
    if let Some(duration) = duration_from_view(view, page) {
        for item in &mut post.media {
            if let MediaItem::Video { primary, fallbacks } = item {
                primary.duration_secs = Some(duration);
                for fb in fallbacks {
                    fb.duration_secs = Some(duration);
                }
            }
        }
    }
    Ok(post)
}

/// Returns the Bvid that names the post and requests its media.
///
/// The requested id wins when the response carries a different one, so an
/// upstream answer cannot rename the post. The upstream value is still checked
/// against the user-supplied rule: an `av` request needs it for the canonical
/// URL, and a malformed id must never be interpolated into one.
pub(super) fn canonical_bvid(id: &VideoId, view: &Value) -> Result<String> {
    let upstream = view
        .get("bvid")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    if upstream.is_some_and(|bvid| !is_valid_bvid(bvid)) {
        return Err(Error::UpstreamChanged);
    }
    match id {
        VideoId::Bvid(requested) => Ok(requested.clone()),
        VideoId::Aid(_) => upstream.map(str::to_owned).ok_or(Error::UpstreamChanged),
    }
}

pub(super) fn cid_from_view(view: &Value, page: Option<usize>) -> Result<u64> {
    if let Some(page) = page {
        if let Some(cid) = page
            .checked_sub(1)
            .and_then(|index| view.get("pages")?.as_array()?.get(index))
            .and_then(|page| page.get("cid"))
            .and_then(Value::as_u64)
        {
            return Ok(cid);
        }
        if page != 1 {
            return Err(Error::NotFound);
        }
    }

    view.get("cid")
        .and_then(Value::as_u64)
        .or_else(|| view.pointer("/pages/0/cid").and_then(Value::as_u64))
        .ok_or(Error::UpstreamChanged)
}

fn title_from_view(view: &Value) -> Option<String> {
    view.get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn cover_from_view(view: &Value) -> Option<Url> {
    view.get("pic")
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https)
}

fn desc_from_view(view: &Value) -> Option<String> {
    view.get("desc")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "-")
        .map(str::to_owned)
}

fn duration_from_view(view: &Value, page: Option<usize>) -> Option<u64> {
    if let Some(page) = page
        && let Some(duration) = page
            .checked_sub(1)
            .and_then(|index| view.get("pages")?.as_array()?.get(index))
            .and_then(|entry| entry.get("duration"))
            .and_then(Value::as_u64)
            .filter(|secs| *secs > 0)
    {
        return Some(duration);
    }
    view.get("duration")
        .and_then(Value::as_u64)
        .filter(|secs| *secs > 0)
}

fn parse_reviewed_https(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS).then_some(url)
}

fn build_post_from_data(
    bvid: &str,
    aid: Option<u64>,
    title: Option<String>,
    cover_url: Option<Url>,
    page: Option<usize>,
    mut sources: Vec<MediaSource>,
) -> Result<ResolvedPost> {
    if sources.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let primary = sources.remove(0);
    let post_id = aid.map_or_else(|| bvid.to_owned(), |aid| aid.to_string());
    let mut canonical_url = Url::parse(&format!("https://www.bilibili.com/video/{bvid}"))
        .map_err(|_| Error::UpstreamChanged)?;
    if let Some(page) = page.filter(|page| *page > 1) {
        canonical_url
            .query_pairs_mut()
            .append_pair("p", &page.to_string());
    }

    Ok(ResolvedPost::new_video(
        PlatformId::Bilibili,
        post_id,
        canonical_url,
        title,
        cover_url,
        primary,
        sources,
    ))
}

#[cfg(test)]
pub(super) fn build_post_from_payloads(view: &Value, play: &Value) -> Result<ResolvedPost> {
    build_post_from_payloads_for_page(view, play, None)
}

#[cfg(test)]
pub(super) fn build_post_from_payloads_for_page(
    view: &Value,
    play: &Value,
    page: Option<usize>,
) -> Result<ResolvedPost> {
    let requested = VideoId::Bvid(
        view.get("bvid")
            .and_then(Value::as_str)
            .ok_or(Error::UpstreamChanged)?
            .to_owned(),
    );
    build_post_from_view_payload(&requested, view, play, page)
}

/// Applies the production id rule to a view payload, minus the playurl request.
#[cfg(test)]
pub(super) fn build_post_from_view_payload(
    id: &VideoId,
    view: &Value,
    play: &Value,
    page: Option<usize>,
) -> Result<ResolvedPost> {
    let bvid = canonical_bvid(id, view)?;
    build_post_from_data(
        &bvid,
        view.get("aid").and_then(Value::as_u64),
        title_from_view(view),
        cover_from_view(view),
        page,
        collect_play_sources(play),
    )
}

pub(super) fn collect_play_sources(play: &Value) -> Vec<MediaSource> {
    let sources = collect_durl_sources(play);
    let mut seen = HashSet::with_capacity(sources.len());
    let mut unique = Vec::with_capacity(sources.len());
    for source in sources {
        if seen.insert(source.url.clone()) {
            unique.push(source);
        }
    }
    unique
}

fn collect_durl_sources(play: &Value) -> Vec<MediaSource> {
    let Some(durl) = play.get("durl").and_then(Value::as_array) else {
        return Vec::new();
    };
    // Multiple durl entries are sequential segments, not fallbacks.
    if durl.len() != 1 {
        return Vec::new();
    }

    let item = &durl[0];
    let size_hint = item.get("size").and_then(Value::as_u64);
    // Do not infer codecs absent from progressive metadata.
    let tier = play
        .get("quality")
        .and_then(Value::as_u64)
        .and_then(bilibili_qn_label);
    let codec_tag = play
        .get("video_codecid")
        .and_then(Value::as_u64)
        .and_then(bilibili_codecid_tag);
    let label = match (tier, codec_tag) {
        (Some(t), Some(c)) => Some(format!("{t}/{c}")),
        (Some(t), None) => Some(t.to_owned()),
        (None, Some(c)) => Some(c.to_owned()),
        (None, None) => None,
    };
    let codec = play
        .get("video_codecid")
        .and_then(Value::as_u64)
        .map(bilibili_codecid_to_codec)
        .unwrap_or(VideoCodec::Unknown);
    let mut sources = Vec::new();
    if let Some(mut source) = media_url_item_to_source(item, "url", MediaSourceKind::Direct) {
        source.label = label.clone();
        source.codec = codec;
        sources.push(source);
    }
    if let Some(backups) = item.get("backup_url").and_then(Value::as_array) {
        for backup in backups {
            if let Some(raw) = backup.as_str()
                && let Some(mut source) =
                    https_media_source(raw, size_hint, MediaSourceKind::Derived)
            {
                source.label = label.clone();
                source.codec = codec;
                sources.push(source);
            }
        }
    }
    sources
}

/// Maps known `video_codecid` values to display tags.
fn bilibili_codecid_tag(codecid: u64) -> Option<&'static str> {
    match codecid {
        7 => Some("AVC"),
        12 => Some("HEVC"),
        13 => Some("AV1"),
        _ => None,
    }
}

fn bilibili_codecid_to_codec(codecid: u64) -> VideoCodec {
    match codecid {
        7 => VideoCodec::H264,
        12 => VideoCodec::H265,
        _ => VideoCodec::Unknown,
    }
}

fn bilibili_qn_label(qn: u64) -> Option<&'static str> {
    Some(match qn {
        127 => "8K",
        126 => "Dolby",
        125 => "HDR",
        120 => "4K",
        116 => "1080P60",
        112 => "1080P+",
        80 => "1080P",
        74 => "720P60",
        64 => "720P",
        32 => "480P",
        16 => "360P",
        _ => return None,
    })
}

fn media_url_item_to_source(
    item: &Value,
    url_key: &str,
    kind: MediaSourceKind,
) -> Option<MediaSource> {
    let raw = item
        .get(url_key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())?;
    let size_hint = item.get("size").and_then(Value::as_u64);
    https_media_source(raw, size_hint, kind)
}

fn https_media_source(
    raw: &str,
    size_hint: Option<u64>,
    kind: MediaSourceKind,
) -> Option<MediaSource> {
    let url = Url::parse(raw).ok()?;
    if !is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS) {
        return None;
    }
    Some(MediaSource {
        url,
        codec: VideoCodec::Unknown,
        provenance: kind,
        width: None,
        height: None,
        size_hint,
        decode_key: None,
        label: None,
        bitrate_bps: None,
        duration_secs: None,
        thumb_url: None,
    })
}

pub(super) fn parse_dynamic_post(dyn_id: &str, payload: &Value) -> Result<ResolvedPost> {
    let code = payload.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        return Err(match code {
            -352 | -412 => Error::RateLimited,
            4101152 | -404 => Error::NotFound,
            -101 => Error::LoginRequired,
            _ => Error::UpstreamChanged,
        });
    }
    let module_dynamic = payload
        .pointer("/data/item/modules/module_dynamic")
        .ok_or(Error::UpstreamChanged)?;
    let desc_text = module_dynamic
        .pointer("/desc/text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut title: Option<String> = None;
    let mut content: Option<String> = desc_text.clone();
    let mut items: Vec<MediaItem> = Vec::new();

    if let Some(major) = module_dynamic.get("major").filter(|v| !v.is_null()) {
        let major_type = major
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match major_type {
            "MAJOR_TYPE_OPUS" => {
                if let Some(opus) = major.get("opus") {
                    title = opus
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let opus_text = opus
                        .pointer("/summary/text")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    if opus_text.is_some() {
                        content = opus_text;
                    }
                    if let Some(pics) = opus.get("pics").and_then(Value::as_array) {
                        for pic in pics {
                            let Some(img_raw) = pic.get("url").and_then(Value::as_str) else {
                                continue;
                            };
                            let Some(img_url) = parse_reviewed_https(img_raw) else {
                                continue;
                            };
                            let width = pic
                                .get("width")
                                .and_then(Value::as_u64)
                                .and_then(|v| u32::try_from(v).ok())
                                .filter(|v| *v > 0);
                            let height = pic
                                .get("height")
                                .and_then(Value::as_u64)
                                .and_then(|v| u32::try_from(v).ok())
                                .filter(|v| *v > 0);
                            let image_src = MediaSource::new(img_url)
                                .with_provenance(MediaSourceKind::Direct)
                                .with_dimensions(width, height);
                            let live_url = pic
                                .get("live_url")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .and_then(parse_reviewed_https);
                            if let Some(video_url) = live_url {
                                let video_src = MediaSource::new(video_url)
                                    .with_provenance(MediaSourceKind::Direct)
                                    .with_dimensions(width, height)
                                    .with_thumb_url(Some(image_src.url.clone()));
                                items.push(MediaItem::live_photo(image_src, video_src));
                            } else {
                                items.push(MediaItem::Image { source: image_src });
                            }
                        }
                    }
                }
            }
            "MAJOR_TYPE_DRAW" => {
                if let Some(draw_items) = major.pointer("/draw/items").and_then(Value::as_array) {
                    for pic in draw_items {
                        if let Some(url) = pic
                            .get("src")
                            .and_then(Value::as_str)
                            .and_then(parse_reviewed_https)
                        {
                            let width = pic
                                .get("width")
                                .and_then(Value::as_u64)
                                .and_then(|v| u32::try_from(v).ok())
                                .filter(|v| *v > 0);
                            let height = pic
                                .get("height")
                                .and_then(Value::as_u64)
                                .and_then(|v| u32::try_from(v).ok())
                                .filter(|v| *v > 0);
                            items.push(MediaItem::Image {
                                source: MediaSource::new(url)
                                    .with_provenance(MediaSourceKind::Direct)
                                    .with_dimensions(width, height),
                            });
                        }
                    }
                }
            }
            "MAJOR_TYPE_ARCHIVE"
            | "MAJOR_TYPE_PGC"
            | "MAJOR_TYPE_MUSIC"
            | "MAJOR_TYPE_COMMON"
            | "MAJOR_TYPE_LIVE"
            | "MAJOR_TYPE_MEDIALIST"
            | "MAJOR_TYPE_COURSES"
            | "MAJOR_TYPE_UGC_SEASON"
            | "MAJOR_TYPE_UPOWER_COMMON" => {
                let sub_key = match major_type {
                    "MAJOR_TYPE_ARCHIVE" => "archive",
                    "MAJOR_TYPE_PGC" => "pgc",
                    "MAJOR_TYPE_MUSIC" => "music",
                    "MAJOR_TYPE_COMMON" => "common",
                    "MAJOR_TYPE_LIVE" => "live",
                    "MAJOR_TYPE_MEDIALIST" => "medialist",
                    "MAJOR_TYPE_COURSES" => "courses",
                    "MAJOR_TYPE_UGC_SEASON" => "ugc_season",
                    _ => "upower_common",
                };
                if let Some(sub) = major.get(sub_key) {
                    if title.is_none() {
                        title = sub
                            .get("title")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                    }
                    if content.is_none() {
                        content = sub
                            .get("desc")
                            .or_else(|| sub.get("sub_title"))
                            .or_else(|| sub.get("desc_first"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned);
                    }
                    if let Some(cover) = sub
                        .get("cover")
                        .and_then(Value::as_str)
                        .and_then(parse_reviewed_https)
                    {
                        items.push(MediaItem::Image {
                            source: MediaSource::new(cover)
                                .with_provenance(MediaSourceKind::Direct),
                        });
                    }
                }
            }
            _ => {}
        }
    }

    let canonical_url = Url::parse(&format!("https://www.bilibili.com/opus/{dyn_id}"))
        .map_err(|_| Error::UpstreamChanged)?;
    let cover_url = items.iter().find_map(|item| match item {
        MediaItem::Image { source } | MediaItem::Animation { source } => Some(source.url.clone()),
        MediaItem::LivePhoto { image, .. } => Some(image.url.clone()),
        _ => None,
    });

    if items.is_empty() {
        let text = content
            .clone()
            .or_else(|| title.clone())
            .ok_or(Error::MediaUnavailable)?;
        return ResolvedPost::new_text(
            PlatformId::Bilibili,
            dyn_id,
            canonical_url,
            title,
            Some(text),
        );
    }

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
            PlatformId::Bilibili,
            dyn_id,
            canonical_url,
            title,
            cover_url,
            images,
        )?
    } else {
        ResolvedPost::new_mixed(
            PlatformId::Bilibili,
            dyn_id,
            canonical_url,
            title,
            cover_url,
            items,
        )?
    };
    post.content = content;
    Ok(post)
}

pub(super) fn parse_audio_post(
    sid: u64,
    info_payload: &Value,
    play_payload: &Value,
) -> Result<ResolvedPost> {
    let info_code = info_payload
        .get("code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    if info_code != 0 {
        return Err(match info_code {
            4511001 | -404 => Error::NotFound,
            -352 | -412 => Error::RateLimited,
            _ => Error::UpstreamChanged,
        });
    }
    let info = info_payload
        .get("data")
        .filter(|v| !v.is_null())
        .ok_or(Error::NotFound)?;
    let cdns = play_payload
        .pointer("/data/cdns")
        .and_then(Value::as_array)
        .ok_or(Error::MediaUnavailable)?;
    let audio_url = cdns
        .iter()
        .filter_map(Value::as_str)
        .find_map(parse_reviewed_https)
        .ok_or(Error::MediaUnavailable)?;

    let title = info
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let intro = info
        .get("intro")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let cover_url = info
        .get("cover")
        .and_then(Value::as_str)
        .and_then(parse_reviewed_https);
    let duration_secs = info
        .get("duration")
        .and_then(Value::as_u64)
        .filter(|secs| *secs > 0);

    let source = MediaSource::new(audio_url)
        .with_provenance(MediaSourceKind::Direct)
        .with_duration_secs(duration_secs)
        .with_thumb_url(cover_url.clone())
        .with_label("audio");
    let canonical_url = Url::parse(&format!("https://www.bilibili.com/audio/au{sid}"))
        .map_err(|_| Error::UpstreamChanged)?;

    let mut post = ResolvedPost::new_audio(
        PlatformId::Bilibili,
        format!("au{sid}"),
        canonical_url,
        title,
        cover_url,
        source,
    );
    post.content = intro;
    Ok(post)
}

pub(super) fn build_post_from_ytdlp(requested_url: &Url, info: YtDlpInfo) -> Result<ResolvedPost> {
    if info.is_live {
        return Err(Error::UnsupportedContent(
            crate::i18n::t("media.ytdlp.live_unsupported").into(),
        ));
    }
    let canonical_url = info
        .webpage_url
        .filter(is_allowed_bilibili_webpage)
        .unwrap_or_else(|| requested_url.clone());
    let cover_url = info
        .thumbnail_url
        .filter(|url| is_reviewed_https_url(url, REVIEWED_MEDIA_HOSTS));
    let source = MediaSource::new(canonical_url.clone())
        .with_provenance(MediaSourceKind::External)
        .with_codec(info.codec)
        .with_dimensions(info.width, info.height)
        .with_size_hint(info.size_hint)
        .with_duration_secs(info.duration_secs)
        .with_thumb_url(cover_url.clone());
    let mut post = if info.is_audio_only {
        ResolvedPost::new_audio(
            PlatformId::Bilibili,
            info.id,
            canonical_url,
            info.title,
            cover_url,
            source,
        )
    } else {
        ResolvedPost::new_video(
            PlatformId::Bilibili,
            info.id,
            canonical_url,
            info.title,
            cover_url,
            source,
            Vec::new(),
        )
    };
    post.content = info.description;
    Ok(post)
}

fn is_allowed_bilibili_webpage(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            let h = host.to_ascii_lowercase();
            h == "bilibili.com"
                || h.ends_with(".bilibili.com")
                || h == "bilibili.tv"
                || h.ends_with(".bilibili.tv")
        })
}
