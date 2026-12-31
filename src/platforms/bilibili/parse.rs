use std::collections::HashSet;

use serde_json::Value;
use url::Url;

use crate::{
    error::{Error, Result},
    model::{MediaItem, MediaKind, PlatformId, Post, PostKind},
};

const MAX_MEDIA_URL_LEN: usize = 4096;

pub fn is_reviewed_media_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "bilivideo.com"
        || host.ends_with(".bilivideo.com")
        || host == "bilivideo.cn"
        || host.ends_with(".bilivideo.cn")
        || host == "hdslb.com"
        || host.ends_with(".hdslb.com")
        || host == "biliimg.com"
        || host.ends_with(".biliimg.com")
        || host == "akamaized.net"
        || host.ends_with(".akamaized.net")
}

#[derive(Debug)]
pub struct VideoMetadata {
    pub cid: u64,
    pub bvid: String,
    pub title: String,
    pub content: String,
    pub thumb_url: Option<String>,
    pub author: Option<String>,
    pub width: u32,
    pub height: u32,
    pub duration: f64,
}

pub fn parse_view(payload: &[u8], requested_page: Option<u32>) -> Result<VideoMetadata> {
    let root: Value = serde_json::from_slice(payload).map_err(|_| Error::UpstreamChanged)?;
    check_api_code(&root)?;
    let view = root
        .get("data")
        .and_then(|data| data.get("View"))
        .filter(|view| view.is_object())
        .ok_or(Error::UpstreamChanged)?;

    let bvid = view
        .get("bvid")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let title = view
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mut content = view
        .get("desc")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    content = content.trim().to_owned();
    if content == "-" {
        content.clear();
    }
    let author = view
        .get("owner")
        .and_then(|owner| owner.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let base = base_url();
    let thumb_url = view
        .get("pic")
        .and_then(Value::as_str)
        .and_then(|raw| normalize_media_url(raw, &base))
        .map(|url| url.to_string());

    let requested = requested_page.unwrap_or(1);
    let pages = view.get("pages").and_then(Value::as_array);
    let page = pages.and_then(|pages| {
        pages
            .iter()
            .find(|page| page.get("page").and_then(Value::as_u64) == Some(requested as u64))
            .or_else(|| pages.first())
    });

    let cid = page
        .and_then(|page| page.get("cid"))
        .and_then(Value::as_u64)
        .or_else(|| view.get("cid").and_then(Value::as_u64))
        .ok_or(Error::UpstreamChanged)?;
    let duration = page
        .and_then(|page| page.get("duration"))
        .and_then(number_as_f64)
        .or_else(|| view.get("duration").and_then(number_as_f64))
        .unwrap_or(0.0);
    let dimension = page
        .and_then(|page| page.get("dimension"))
        .or_else(|| view.get("dimension"));
    let width = dimension
        .and_then(|dimension| dimension.get("width"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let height = dimension
        .and_then(|dimension| dimension.get("height"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;

    Ok(VideoMetadata {
        cid,
        bvid,
        title,
        content,
        thumb_url,
        author,
        width,
        height,
        duration,
    })
}

struct DurlSelection {
    urls: Vec<String>,
    quality: i64,
}

struct DashSelection {
    video_url: String,
    video_backups: Vec<String>,
    quality: u64,
    audio_url: Option<String>,
    audio_backups: Vec<String>,
    width: u32,
    height: u32,
    duration: Option<f64>,
}

pub fn build_video_post(
    metadata: VideoMetadata,
    durl_payload: Option<&[u8]>,
    dash_payload: Option<&[u8]>,
    raw_url: &str,
) -> Result<Post> {
    let mut errors = Vec::new();
    let durl = match durl_payload {
        Some(payload) => match parse_durl_candidate(payload) {
            Ok(value) => value,
            Err(error) => {
                errors.push(error);
                None
            }
        },
        None => None,
    };
    let dash = match dash_payload {
        Some(payload) => match parse_dash_candidate(payload) {
            Ok(value) => value,
            Err(error) => {
                errors.push(error);
                None
            }
        },
        None => None,
    };

    let durl_height = durl
        .as_ref()
        .map(|value| quality_height(value.quality))
        .unwrap_or(0);
    let durl_quality = durl.as_ref().map(|value| value.quality).unwrap_or(0);
    let dash_height = dash.as_ref().map(|value| value.height).unwrap_or(0);
    let dash_quality = dash.as_ref().map(|value| value.quality).unwrap_or(0);
    let dash_is_better = dash_height > durl_height
        || (dash_height == durl_height && dash_quality as i64 > durl_quality);
    let use_dash = dash.is_some() && (durl.is_none() || dash_is_better);

    let media = if use_dash {
        let dash = dash.ok_or(Error::UpstreamChanged)?;
        let duration = dash
            .duration
            .filter(|value| *value > 0.0)
            .or_else(|| (metadata.duration > 0.0).then_some(metadata.duration));
        MediaItem {
            kind: MediaKind::Video,
            url: dash.video_url,
            video_url: None,
            audio_url: dash.audio_url,
            audio_backup_urls: dash.audio_backups,
            thumb_url: metadata.thumb_url.clone(),
            width: dash.width,
            height: dash.height,
            duration,
            backup_urls: dash.video_backups,
        }
    } else if let Some(durl) = durl {
        let Some(primary) = durl.urls.first().cloned() else {
            return Err(Error::MediaUnavailable);
        };
        let backups = durl.urls.into_iter().skip(1).collect();
        let duration = (metadata.duration > 0.0).then_some(metadata.duration);
        MediaItem::video(
            primary,
            metadata.thumb_url.clone(),
            metadata.width,
            metadata.height,
            duration,
            backups,
        )
    } else {
        return Err(errors.into_iter().next().unwrap_or(Error::MediaUnavailable));
    };

    Ok(Post {
        platform: PlatformId::Bilibili,
        id: metadata.bvid,
        kind: PostKind::Video,
        title: metadata.title,
        content: metadata.content,
        raw_url: raw_url.to_owned(),
        author: metadata.author,
        media: vec![media],
    })
}

fn parse_durl_candidate(payload: &[u8]) -> Result<Option<DurlSelection>> {
    let root: Value = serde_json::from_slice(payload).map_err(|_| Error::UpstreamChanged)?;
    check_api_code(&root)?;
    let data = root.get("data");
    let Some(durl) = data
        .and_then(|data| data.get("durl"))
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .filter(|item| item.is_object())
    else {
        return Ok(None);
    };

    let base = base_url();
    let mut urls = Vec::new();
    if let Some(raw) = durl.get("url").and_then(Value::as_str) {
        extend_media_candidates(&mut urls, raw, &base);
    }
    if let Some(backups) = durl.get("backup_url").and_then(Value::as_array) {
        for raw in backups {
            if let Some(raw) = raw.as_str() {
                extend_media_candidates(&mut urls, raw, &base);
            }
        }
    }
    if urls.is_empty() {
        return Ok(None);
    }
    let quality = data
        .and_then(|data| data.get("quality"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    Ok(Some(DurlSelection { urls, quality }))
}

fn parse_dash_candidate(payload: &[u8]) -> Result<Option<DashSelection>> {
    let root: Value = serde_json::from_slice(payload).map_err(|_| Error::UpstreamChanged)?;
    check_api_code(&root)?;
    let Some(dash) = root
        .get("data")
        .and_then(|data| data.get("dash"))
        .filter(|dash| dash.is_object())
    else {
        return Ok(None);
    };
    let base = base_url();

    struct VideoChoice {
        id: u64,
        width: u32,
        height: u32,
        codec: u64,
        bandwidth: u64,
        urls: Vec<String>,
    }
    let mut videos = Vec::new();
    if let Some(items) = dash.get("video").and_then(Value::as_array) {
        for item in items {
            let urls = dash_stream_urls(item, &base);
            if urls.is_empty() {
                continue;
            }
            videos.push(VideoChoice {
                id: item.get("id").and_then(Value::as_u64).unwrap_or(0),
                width: item
                    .get("width")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .min(u32::MAX as u64) as u32,
                height: item
                    .get("height")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .min(u32::MAX as u64) as u32,
                codec: item.get("codecid").and_then(Value::as_u64).unwrap_or(0),
                bandwidth: item.get("bandwidth").and_then(Value::as_u64).unwrap_or(0),
                urls,
            });
        }
    }
    let Some(video) = videos.into_iter().max_by_key(|video| {
        (
            video.id,
            video.height,
            video.width,
            codec_preference(video.codec),
            video.bandwidth,
        )
    }) else {
        return Ok(None);
    };

    struct AudioChoice {
        id: u64,
        bandwidth: u64,
        urls: Vec<String>,
    }
    let mut audios = Vec::new();
    if let Some(items) = dash.get("audio").and_then(Value::as_array) {
        for item in items {
            let urls = dash_stream_urls(item, &base);
            if urls.is_empty() {
                continue;
            }
            audios.push(AudioChoice {
                id: item.get("id").and_then(Value::as_u64).unwrap_or(0),
                bandwidth: item.get("bandwidth").and_then(Value::as_u64).unwrap_or(0),
                urls,
            });
        }
    }
    let best_audio = audios
        .into_iter()
        .max_by_key(|audio| (audio.bandwidth, audio.id));
    let (audio_url, audio_backups) = if let Some(audio) = best_audio {
        let mut urls = audio.urls;
        let primary = urls.remove(0);
        (Some(primary), urls)
    } else {
        (None, Vec::new())
    };

    let duration = dash.get("duration").and_then(number_as_f64);
    let quality = video.id;
    let mut video_urls = video.urls;
    let video_url = video_urls.remove(0);
    Ok(Some(DashSelection {
        video_url,
        video_backups: video_urls,
        quality,
        audio_url,
        audio_backups,
        width: video.width,
        height: video.height,
        duration,
    }))
}

fn dash_stream_urls(item: &Value, base: &Url) -> Vec<String> {
    let mut urls = Vec::new();
    for key in ["baseUrl", "base_url"] {
        if let Some(raw) = item.get(key).and_then(Value::as_str) {
            extend_media_candidates(&mut urls, raw, base);
        }
    }
    for key in ["backupUrl", "backup_url"] {
        if let Some(list) = item.get(key).and_then(Value::as_array) {
            for raw in list {
                if let Some(raw) = raw.as_str() {
                    extend_media_candidates(&mut urls, raw, base);
                }
            }
        }
    }
    urls
}

fn codec_preference(codec: u64) -> u64 {
    match codec {
        7 => 3,
        12 => 2,
        13 => 1,
        _ => 0,
    }
}

fn quality_height(qn: i64) -> u32 {
    match qn {
        16 => 360,
        32 => 480,
        64 => 720,
        80 | 112 | 116 => 1080,
        120 | 125 | 126 => 2160,
        127 => 4320,
        _ => 0,
    }
}

pub fn parse_opus(payload: &[u8], id: &str) -> Result<Post> {
    let root: Value = serde_json::from_slice(payload).map_err(|_| Error::UpstreamChanged)?;
    check_api_code(&root)?;
    let item = root
        .get("data")
        .and_then(|data| data.get("item"))
        .filter(|item| item.is_object())
        .ok_or(Error::UpstreamChanged)?;
    let actual_id = item
        .get("id_str")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .unwrap_or(id);

    let mut title = String::new();
    let mut author = None;
    let mut content_parts: Vec<String> = Vec::new();
    let mut media = Vec::new();

    match item.get("modules") {
        Some(Value::Array(modules)) => {
            for module in modules {
                let module_type = module
                    .get("module_type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                match module_type {
                    "MODULE_TYPE_TITLE" => {
                        if let Some(text) = module
                            .get("module_title")
                            .and_then(|title| title.get("text"))
                            .and_then(Value::as_str)
                        {
                            title = text.trim().to_owned();
                        }
                    }
                    "MODULE_TYPE_AUTHOR" => {
                        author = module
                            .get("module_author")
                            .and_then(|author| author.get("name"))
                            .and_then(Value::as_str)
                            .filter(|name| !name.is_empty())
                            .map(str::to_owned);
                    }
                    "MODULE_TYPE_CONTENT" => {
                        parse_opus_paragraphs(
                            module.get("module_content"),
                            &mut content_parts,
                            &mut media,
                        )?;
                    }
                    _ => {}
                }
            }
        }
        Some(Value::Object(modules)) => {
            parse_legacy_dynamic(
                modules,
                &mut title,
                &mut author,
                &mut content_parts,
                &mut media,
            )?;
        }
        _ => return Err(Error::UpstreamChanged),
    }

    dedupe_media(&mut media);
    let content = content_parts
        .into_iter()
        .map(|part| part.trim().to_owned())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned();
    if title.is_empty() && content.is_empty() && media.is_empty() {
        return Err(Error::MediaUnavailable);
    }

    let kind = classify_media(&media);
    Ok(Post {
        platform: PlatformId::Bilibili,
        id: actual_id.to_owned(),
        kind,
        title,
        content,
        raw_url: format!("https://www.bilibili.com/opus/{actual_id}"),
        author,
        media,
    })
}

fn parse_opus_paragraphs(
    content: Option<&Value>,
    content_parts: &mut Vec<String>,
    media: &mut Vec<MediaItem>,
) -> Result<()> {
    let Some(paragraphs) = content
        .and_then(|content| content.get("paragraphs"))
        .and_then(Value::as_array)
    else {
        return Ok(());
    };
    for paragraph in paragraphs {
        if let Some(text) = paragraph.get("text") {
            let mut words = String::new();
            collect_words(text, &mut words);
            if !words.trim().is_empty() {
                content_parts.push(words);
            }
        }
        if let Some(pics) = paragraph
            .get("pic")
            .and_then(|pic| pic.get("pics"))
            .and_then(Value::as_array)
        {
            for pic in pics {
                if let Some(item) = parse_pic(pic)? {
                    media.push(item);
                }
            }
        }
    }
    Ok(())
}

fn parse_legacy_dynamic(
    modules: &serde_json::Map<String, Value>,
    title: &mut String,
    author: &mut Option<String>,
    content_parts: &mut Vec<String>,
    media: &mut Vec<MediaItem>,
) -> Result<()> {
    *author = modules
        .get("module_author")
        .and_then(|author| author.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);

    let Some(dynamic) = modules
        .get("module_dynamic")
        .filter(|value| value.is_object())
    else {
        return Ok(());
    };
    if let Some(desc) = dynamic
        .get("desc")
        .and_then(|desc| desc.get("text"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        content_parts.push(desc.to_owned());
    }

    let Some(major) = dynamic.get("major").filter(|major| major.is_object()) else {
        return Ok(());
    };
    let major_type = major
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match major_type {
        "MAJOR_TYPE_OPUS" => {
            let Some(opus) = major.get("opus") else {
                return Ok(());
            };
            if let Some(opus_title) = opus.get("title").and_then(Value::as_str) {
                *title = opus_title.trim().to_owned();
            }
            if content_parts.is_empty()
                && let Some(summary) = opus
                    .get("summary")
                    .and_then(|summary| summary.get("text"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
            {
                content_parts.push(summary.to_owned());
            }
            if let Some(pics) = opus.get("pics").and_then(Value::as_array) {
                for pic in pics {
                    if let Some(item) = parse_pic(pic)? {
                        media.push(item);
                    }
                }
            }
        }
        "MAJOR_TYPE_ARCHIVE" | "MAJOR_TYPE_COMMON" | "MAJOR_TYPE_PGC" => {
            let key = match major_type {
                "MAJOR_TYPE_ARCHIVE" => "archive",
                "MAJOR_TYPE_COMMON" => "common",
                _ => "pgc",
            };
            if let Some(content) = major.get(key) {
                if title.is_empty()
                    && let Some(value) = content.get("title").and_then(Value::as_str)
                {
                    *title = value.trim().to_owned();
                }
                if content_parts.is_empty()
                    && let Some(desc) = content.get("desc").and_then(Value::as_str)
                    && !desc.trim().is_empty()
                {
                    content_parts.push(desc.trim().to_owned());
                }
                if let Some(cover) = content.get("cover").and_then(Value::as_str)
                    && let Some(item) = image_media(cover, 0, 0, &base_url(), None)
                {
                    media.push(item);
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn parse_pic(pic: &Value) -> Result<Option<MediaItem>> {
    let Some(raw_url) = pic.get("url").and_then(Value::as_str) else {
        return Ok(None);
    };
    let width = pic
        .get("width")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let height = pic
        .get("height")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32;
    let live_url = pic
        .get("live_url")
        .and_then(Value::as_str)
        .filter(|url| !url.trim().is_empty())
        .map(str::to_owned);
    Ok(image_media(raw_url, width, height, &base_url(), live_url))
}

fn image_media(
    raw_url: &str,
    width: u32,
    height: u32,
    base: &Url,
    live_url: Option<String>,
) -> Option<MediaItem> {
    let url = normalize_media_url(raw_url, base)?;
    if let Some(live_url) = live_url
        .as_deref()
        .and_then(|raw| normalize_media_url(raw, base))
    {
        return Some(MediaItem {
            kind: MediaKind::LivePhoto,
            url: url.to_string(),
            video_url: Some(live_url.to_string()),
            audio_url: None,
            audio_backup_urls: Vec::new(),
            thumb_url: None,
            width,
            height,
            duration: None,
            backup_urls: Vec::new(),
        });
    }
    Some(MediaItem {
        kind: MediaKind::Image,
        url: url.to_string(),
        video_url: None,
        audio_url: None,
        audio_backup_urls: Vec::new(),
        thumb_url: None,
        width,
        height,
        duration: None,
        backup_urls: Vec::new(),
    })
}

pub fn parse_audio(info_payload: &[u8], url_payload: &[u8], sid: &str) -> Result<Post> {
    let info_root: Value =
        serde_json::from_slice(info_payload).map_err(|_| Error::UpstreamChanged)?;
    check_api_code(&info_root)?;
    let info = info_root
        .get("data")
        .filter(|data| data.is_object())
        .ok_or(Error::NotFound)?;
    let title = info
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let content = info
        .get("intro")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let author = info
        .get("uname")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let base = base_url();
    let thumb_url = info
        .get("cover")
        .and_then(Value::as_str)
        .and_then(|raw| normalize_media_url(raw, &base))
        .map(|url| url.to_string());
    let duration = info.get("duration").and_then(number_as_f64);

    let url_root: Value =
        serde_json::from_slice(url_payload).map_err(|_| Error::UpstreamChanged)?;
    check_api_code(&url_root)?;
    let mut urls = Vec::new();
    if let Some(cdns) = url_root
        .get("data")
        .and_then(|data| data.get("cdns"))
        .and_then(Value::as_array)
    {
        for raw in cdns {
            let Some(raw) = raw.as_str() else {
                continue;
            };
            extend_media_candidates(&mut urls, raw, &base);
        }
    }
    let Some(primary) = urls.first().cloned() else {
        return Err(Error::MediaUnavailable);
    };
    let backups = urls.into_iter().skip(1).collect();
    let duration = duration.filter(|value| *value > 0.0);

    Ok(Post {
        platform: PlatformId::Bilibili,
        id: sid.to_owned(),
        kind: PostKind::Music,
        title,
        content,
        raw_url: format!("https://www.bilibili.com/audio/au{sid}"),
        author,
        media: vec![MediaItem::audio(primary, thumb_url, duration, backups)],
    })
}

fn check_api_code(root: &Value) -> Result<()> {
    let code = root.get("code").and_then(Value::as_i64).unwrap_or(0);
    if code == 0 {
        return Ok(());
    }
    let message = root
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    let detail = if message.is_empty() {
        format!("code={code}")
    } else {
        message.to_owned()
    };
    Err(match code {
        -404 | 62002 | 62004 => Error::NotFound,
        -352 | 412 => Error::RateLimited,
        4101152 => Error::ContentUnavailable("动态不可见".into()),
        4511001 => Error::ContentUnavailable("音乐未找到或已下架".into()),
        -403 | 62012 => Error::ContentUnavailable(detail),
        _ => {
            if detail.contains("不存在") || detail.contains("不可见") || detail.contains("已下架")
            {
                Error::NotFound
            } else if detail.contains("风控") || detail.contains("412") {
                Error::RateLimited
            } else {
                Error::ContentUnavailable(format!("Bilibili 返回错误: {detail}"))
            }
        }
    })
}

fn collect_words(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            if let Some(words) = map.get("words").and_then(Value::as_str) {
                out.push_str(words);
            }
            for (key, child) in map {
                if key == "words" {
                    continue;
                }
                collect_words(child, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_words(item, out);
            }
        }
        _ => {}
    }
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

fn number_as_f64(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_u64().map(|n| n as f64))
}

fn base_url() -> Url {
    Url::parse("https://www.bilibili.com/").expect("constant Bilibili base URL must parse")
}

const BILIBILI_MIRROR_HOSTS: &[&str] = &[
    "upos-sz-mirrorcos.bilivideo.com",
    "upos-sz-mirrorali.bilivideo.com",
    "upos-sz-mirror08c.bilivideo.com",
    "upos-sz-mirror08h.bilivideo.com",
];

fn extend_media_candidates(urls: &mut Vec<String>, raw: &str, base: &Url) {
    for url in media_candidates(raw, base) {
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
}

fn media_candidates(raw: &str, base: &Url) -> Vec<String> {
    let Some(original) = normalize_media_url(raw, base) else {
        return Vec::new();
    };
    let host = original.host_str().unwrap_or_default().to_ascii_lowercase();
    let is_bilivideo = host == "bilivideo.com" || host.ends_with(".bilivideo.com");
    let redirect_risk = host == "upos-sz-mirrorhw.bilivideo.com";
    let mut urls = Vec::new();
    let mut push = |url: String| {
        if !urls.contains(&url) {
            urls.push(url);
        }
    };
    if !is_bilivideo || !redirect_risk {
        push(original.to_string());
    }
    if is_bilivideo {
        for mirror in BILIBILI_MIRROR_HOSTS {
            if let Ok(mut mirrored) = Url::parse(original.as_str())
                && mirrored.set_host(Some(mirror)).is_ok()
            {
                push(mirrored.to_string());
            }
        }
    }
    if is_bilivideo && redirect_risk {
        push(original.to_string());
    }
    urls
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
        tracing::debug!(host, "skipping unreviewed Bilibili media host");
        return None;
    }
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_host_allowlist() {
        assert!(is_reviewed_media_host("upos-sz-estgoss.bilivideo.com"));
        assert!(is_reviewed_media_host("i1.hdslb.com"));
        assert!(is_reviewed_media_host("upos-hz-mirrorakam.akamaized.net"));
        assert!(!is_reviewed_media_host("bilivideo.com.evil.test"));
        assert!(!is_reviewed_media_host("evil.example.com"));
    }

    #[test]
    fn collects_paragraph_words() {
        let value = serde_json::json!({
            "nodes": [
                {"word": {"words": "hello "}},
                {"word": {"words": "world"}}
            ]
        });
        let mut out = String::new();
        collect_words(&value, &mut out);
        assert_eq!(out, "hello world");
    }
}
