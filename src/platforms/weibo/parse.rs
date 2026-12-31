use std::collections::HashSet;

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use url::Url;

use crate::{
    error::{Error, Result},
    model::{MediaItem, PlatformId, Post, PostKind},
};

const MAX_MEDIA_URL_LEN: usize = 4096;
const MAX_RETWEET_DEPTH: usize = 3;
const TITLE_MAX_CHARS: usize = 100;
const TV_SUCCESS_CODE: &str = "100000";

#[derive(Debug, Default, Deserialize)]
struct User {
    #[serde(default)]
    screen_name: Option<String>,
}

#[derive(Debug, Default, Deserialize, Clone)]
struct Pic {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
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

#[derive(Debug, Default, Deserialize, Clone)]
struct PageInfo {
    #[serde(default)]
    object_type: Option<String>,
    #[serde(default, deserialize_with = "string_or_url")]
    page_pic: Option<String>,
    #[serde(default)]
    media_info: Option<MediaInfo>,
    #[serde(default)]
    short_url: Option<String>,
}

#[derive(Debug, Default, Deserialize, Clone)]
struct MediaInfo {
    #[serde(default)]
    playback_list: Vec<Playback>,
    #[serde(default)]
    mp4_hd_url: Option<String>,
    #[serde(default)]
    mp4_sd_url: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
}

#[derive(Debug, Default, Deserialize, Clone)]
struct Playback {
    #[serde(default)]
    play_info: Option<PlayInfo>,
}

#[derive(Debug, Default, Deserialize, Clone)]
struct PlayInfo {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    bitrate: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct MixMediaInfo {
    #[serde(default)]
    items: Vec<MixItem>,
}

#[derive(Debug, Default, Deserialize)]
struct MixItem {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    data: Option<MixData>,
}

#[derive(Debug, Default, Deserialize)]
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
    #[serde(default, deserialize_with = "string_or_url")]
    page_pic: Option<String>,
    #[serde(default)]
    media_info: Option<MediaInfo>,
}

#[derive(Debug, Default, Deserialize)]
struct StatusResponse {
    #[serde(default)]
    ok: Option<i64>,
    #[serde(default)]
    error_code: Option<i64>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    text_raw: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    user: Option<User>,
    #[serde(default)]
    pic_ids: Option<Vec<String>>,
    #[serde(default)]
    pic_infos: Option<IndexMap<String, PicInfo>>,
    #[serde(default)]
    page_info: Option<PageInfo>,
    #[serde(default)]
    mix_media_info: Option<MixMediaInfo>,
    #[serde(default)]
    retweeted_status: Option<Box<StatusResponse>>,
}

#[derive(Debug, Default, Deserialize)]
struct TvResponse {
    #[serde(default)]
    code: Option<Value>,
    #[serde(default)]
    data: Option<TvData>,
}

#[derive(Debug, Default, Deserialize)]
struct TvData {
    #[serde(rename = "Component_Play_Playinfo", default)]
    play: Option<TvPlay>,
}

#[derive(Debug, Default, Deserialize)]
struct TvPlay {
    #[serde(default)]
    urls: Option<IndexMap<String, Value>>,
    #[serde(default)]
    cover_image: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    duration_time: Option<f64>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    nickname: Option<String>,
}

fn string_or_url<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text),
        Some(Value::Object(map)) => map.get("url").and_then(Value::as_str).map(str::to_owned),
        Some(Value::Number(number)) => Some(number.to_string()),
        Some(Value::Bool(flag)) => Some(flag.to_string()),
        Some(Value::Array(_)) => None,
    })
}

pub fn parse_status(payload: &[u8], raw_url: &Url, id: &str) -> Result<Post> {
    let status: StatusResponse =
        serde_json::from_slice(payload).map_err(|_| Error::UpstreamChanged)?;

    if status.ok == Some(-100) {
        return Err(Error::LoginRequired);
    }
    if status.ok == Some(0)
        || status.error_code == Some(20101)
        || status.message.as_deref().is_some_and(|msg| {
            msg.contains("不存在") || msg.contains("已删除") || msg.contains("不可见")
        })
    {
        return Err(Error::NotFound);
    }
    if status.ok.is_none()
        && status.error_code.is_none()
        && status.text_raw.is_none()
        && status.text.is_none()
        && !has_media_container(&status)
        && status.retweeted_status.is_none()
    {
        return Err(Error::UpstreamChanged);
    }

    let mut content = extract_text(&status);
    let mut media = Vec::new();
    collect_status_media(&status, raw_url, 0, &mut media)?;
    dedupe_media(&mut media);

    if content.is_empty()
        && let Some(retweeted) = &status.retweeted_status
    {
        content = extract_text(retweeted);
    }
    if media.is_empty() && content.is_empty() {
        return Err(Error::MediaUnavailable);
    }

    let kind = classify_media(&media);
    let title = first_line(&content);
    let author = status
        .user
        .as_ref()
        .and_then(|user| user.screen_name.clone())
        .filter(|name| !name.is_empty());

    Ok(Post {
        platform: PlatformId::Weibo,
        id: id.to_owned(),
        kind,
        title,
        content,
        raw_url: raw_url.to_string(),
        author,
        media,
    })
}

pub fn parse_tv(payload: &[u8], raw_url: &Url, oid: &str) -> Result<Post> {
    let response: TvResponse =
        serde_json::from_slice(payload).map_err(|_| Error::UpstreamChanged)?;
    let code = response.code.as_ref().ok_or(Error::UpstreamChanged)?;
    let success = code.as_i64() == Some(100_000) || code.as_str() == Some(TV_SUCCESS_CODE);
    if !success {
        return Err(Error::NotFound);
    }

    let data = response.data.ok_or(Error::UpstreamChanged)?;
    let play = data.play.ok_or(Error::NotFound)?;

    let mut urls: Vec<(u32, String)> = Vec::new();
    if let Some(raw_urls) = &play.urls {
        for (label, value) in raw_urls {
            let Some(raw) = value.as_str() else {
                continue;
            };
            let Some(url) = normalize_media_url(raw, raw_url) else {
                continue;
            };
            let text = url.to_string();
            if urls.iter().any(|(_, existing)| *existing == text) {
                continue;
            }
            urls.push((quality_score(label, raw), text));
        }
    }
    urls.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    let Some(primary) = urls.first().map(|(_, url)| url.clone()) else {
        return Err(Error::MediaUnavailable);
    };
    let backup_urls = urls.into_iter().skip(1).map(|(_, url)| url).collect();

    let thumb_url = play
        .cover_image
        .as_deref()
        .and_then(|raw| normalize_media_url(raw, raw_url))
        .map(|url| url.to_string());
    let content = play
        .text
        .as_deref()
        .map(strip_html_fragment)
        .map(|text| text.trim().to_owned())
        .unwrap_or_default();
    let title = first_line(&content);
    let author = play
        .nickname
        .or(play.author)
        .filter(|name| !name.is_empty());

    Ok(Post {
        platform: PlatformId::Weibo,
        id: oid.to_owned(),
        kind: PostKind::Video,
        title,
        content,
        raw_url: raw_url.to_string(),
        author,
        media: vec![MediaItem::video(
            primary,
            thumb_url,
            0,
            0,
            play.duration_time,
            backup_urls,
        )],
    })
}

pub fn is_reviewed_media_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "sinaimg.cn"
        || host.ends_with(".sinaimg.cn")
        || host == "weibocdn.com"
        || host.ends_with(".weibocdn.com")
        || host == "video.weibo.com"
        || host == "video.weibo.cn"
}

fn has_media_container(status: &StatusResponse) -> bool {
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

fn extract_text(status: &StatusResponse) -> String {
    let raw = if let Some(text) = status.text_raw.as_deref() {
        text.to_owned()
    } else if let Some(html) = status.text.as_deref() {
        strip_html_fragment(html)
    } else {
        String::new()
    };
    let mut text = raw.replace("\r\n", "\n").replace('\r', "\n");
    if let Some(short_url) = status
        .page_info
        .as_ref()
        .and_then(|page| page.short_url.as_deref())
        .filter(|url| !url.is_empty())
    {
        text = text.replace(short_url, "");
    }
    text.trim().to_owned()
}

fn collect_status_media(
    status: &StatusResponse,
    base: &Url,
    depth: usize,
    out: &mut Vec<MediaItem>,
) -> Result<()> {
    if depth > MAX_RETWEET_DEPTH {
        return Err(Error::UpstreamChanged);
    }

    if let Some(mix) = &status.mix_media_info
        && !mix.items.is_empty()
    {
        for item in &mix.items {
            let data = item.data.as_ref().ok_or(Error::UpstreamChanged)?;
            collect_mix_item(item, data, base, out)?;
        }
        return Ok(());
    }

    if let Some(infos) = &status.pic_infos
        && !infos.is_empty()
    {
        collect_pic_infos(status, infos, base, out)?;
        return Ok(());
    }

    if let Some(page) = &status.page_info
        && page.object_type.as_deref() == Some("video")
    {
        if let Some(media) = page_video_media(page, base)? {
            out.push(media);
        }
        return Ok(());
    }

    if let Some(retweeted) = &status.retweeted_status {
        collect_status_media(retweeted, base, depth + 1, out)?;
    }
    Ok(())
}

fn collect_pic_infos(
    status: &StatusResponse,
    infos: &IndexMap<String, PicInfo>,
    base: &Url,
    out: &mut Vec<MediaItem>,
) -> Result<()> {
    let mut ordered: Vec<&PicInfo> = Vec::with_capacity(infos.len());
    let mut seen: HashSet<&str> = HashSet::with_capacity(infos.len());

    if let Some(ids) = &status.pic_ids {
        for id in ids {
            if let Some(info) = infos.get(id)
                && seen.insert(id.as_str())
            {
                ordered.push(info);
            }
        }
    }
    for (id, info) in infos {
        if seen.insert(id.as_str()) {
            ordered.push(info);
        }
    }

    for info in ordered {
        collect_pic_info(info, base, out)?;
    }
    Ok(())
}

fn collect_pic_info(info: &PicInfo, base: &Url, out: &mut Vec<MediaItem>) -> Result<()> {
    let kind = info.kind.as_deref().unwrap_or("pic").to_ascii_lowercase();
    let largest = info.largest.as_ref();
    let thumbnail = info.thumbnail.as_ref();
    let cover = pic_url(thumbnail, base).or_else(|| pic_url(largest, base));
    let width = largest.and_then(|pic| pic.width).unwrap_or(0);
    let height = largest.and_then(|pic| pic.height).unwrap_or(0);

    if matches!(kind.as_str(), "livephoto" | "gif" | "video")
        && let Some(raw_video) = info
            .video
            .as_deref()
            .filter(|value| !value.trim().is_empty())
    {
        let Some(video_url) = normalize_media_url(raw_video, base) else {
            return Ok(());
        };
        let video_text = video_url.to_string();
        let cover_text = cover.map(|url| url.to_string());
        match kind.as_str() {
            "livephoto" => {
                let image_url = pic_url(largest, base).or_else(|| pic_url(thumbnail, base));
                if let Some(image_url) = image_url {
                    out.push(MediaItem::live_photo(
                        image_url.to_string(),
                        video_text,
                        cover_text,
                        width,
                        height,
                    ));
                } else {
                    out.push(MediaItem::video(
                        video_text,
                        cover_text,
                        width,
                        height,
                        None,
                        Vec::new(),
                    ));
                }
            }
            "gif" => out.push(MediaItem::gif(video_text, cover_text, width, height)),
            _ => out.push(MediaItem::video(
                video_text,
                cover_text,
                width,
                height,
                None,
                Vec::new(),
            )),
        }
        return Ok(());
    }

    if let Some(image_url) = pic_url(largest, base).or_else(|| pic_url(thumbnail, base)) {
        out.push(MediaItem::image(
            image_url.to_string(),
            cover.map(|url| url.to_string()),
            width,
            height,
        ));
        return Ok(());
    }

    if has_raw_pic_url(largest) || has_raw_pic_url(thumbnail) {
        return Ok(());
    }
    Err(Error::UpstreamChanged)
}

fn collect_mix_item(
    item: &MixItem,
    data: &MixData,
    base: &Url,
    out: &mut Vec<MediaItem>,
) -> Result<()> {
    let kind = item
        .kind
        .as_deref()
        .or(data.kind.as_deref())
        .or(data.object_type.as_deref())
        .unwrap_or("pic")
        .to_ascii_lowercase();
    let cover =
        pic_url(data.thumbnail.as_ref(), base).or_else(|| pic_url(data.largest.as_ref(), base));
    let width = data.largest.as_ref().and_then(|pic| pic.width).unwrap_or(0);
    let height = data
        .largest
        .as_ref()
        .and_then(|pic| pic.height)
        .unwrap_or(0);

    match kind.as_str() {
        "video" => {
            let page = PageInfo {
                object_type: Some("video".into()),
                page_pic: data.page_pic.clone(),
                media_info: data.media_info.clone(),
                short_url: None,
            };
            if let Some(media) = page_video_media(&page, base)? {
                out.push(media);
            }
        }
        "livephoto" | "gif" => {
            if let Some(raw_video) = data
                .video
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                && let Some(video_url) = normalize_media_url(raw_video, base)
            {
                let video_text = video_url.to_string();
                let cover_text = cover.map(|url| url.to_string());
                if kind == "livephoto" {
                    let image_url = pic_url(data.largest.as_ref(), base)
                        .or_else(|| pic_url(data.thumbnail.as_ref(), base));
                    if let Some(image_url) = image_url {
                        out.push(MediaItem::live_photo(
                            image_url.to_string(),
                            video_text,
                            cover_text,
                            width,
                            height,
                        ));
                        return Ok(());
                    }
                }
                if kind == "gif" {
                    out.push(MediaItem::gif(video_text, cover_text, width, height));
                } else {
                    out.push(MediaItem::video(
                        video_text,
                        cover_text,
                        width,
                        height,
                        None,
                        Vec::new(),
                    ));
                }
                return Ok(());
            }
            push_mix_photo(data, base, out);
        }
        _ => push_mix_photo(data, base, out),
    }
    Ok(())
}

fn push_mix_photo(data: &MixData, base: &Url, out: &mut Vec<MediaItem>) {
    let largest = data.largest.as_ref();
    let thumbnail = data.thumbnail.as_ref();
    if let Some(image_url) = pic_url(largest, base).or_else(|| pic_url(thumbnail, base)) {
        let thumb = pic_url(thumbnail, base).map(|url| url.to_string());
        let width = largest.and_then(|pic| pic.width).unwrap_or(0);
        let height = largest.and_then(|pic| pic.height).unwrap_or(0);
        out.push(MediaItem::image(
            image_url.to_string(),
            thumb,
            width,
            height,
        ));
    }
}

type VideoCandidate = (Url, Option<u32>, Option<u32>, Option<f64>, Option<u64>);

fn page_video_media(page: &PageInfo, base: &Url) -> Result<Option<MediaItem>> {
    let Some(media_info) = page.media_info.as_ref() else {
        return Ok(None);
    };

    let mut candidates: Vec<VideoCandidate> = Vec::new();
    for playback in &media_info.playback_list {
        let Some(play_info) = playback.play_info.as_ref() else {
            continue;
        };
        let Some(url) = play_info
            .url
            .as_deref()
            .and_then(|raw| normalize_media_url(raw, base))
        else {
            continue;
        };
        let is_video_url =
            play_info.bitrate.is_some() || url.path().to_ascii_lowercase().contains(".mp4");
        if !is_video_url {
            continue;
        }
        if candidates.iter().any(|(existing, ..)| existing == &url) {
            continue;
        }
        candidates.push((
            url,
            play_info.width,
            play_info.height,
            play_info.duration,
            play_info.bitrate,
        ));
    }
    for raw in [
        media_info.mp4_hd_url.as_deref(),
        media_info.mp4_sd_url.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let Some(url) = normalize_media_url(raw, base) else {
            continue;
        };
        if !candidates.iter().any(|(existing, ..)| existing == &url) {
            candidates.push((url, None, None, media_info.duration, None));
        }
    }
    candidates.sort_by_key(|(_, width, height, _, bitrate)| {
        let area = width.unwrap_or(0).saturating_mul(height.unwrap_or(0));
        std::cmp::Reverse((bitrate.unwrap_or(0), area))
    });

    let Some((primary_url, width, height, duration, _)) = candidates.first().cloned() else {
        return Ok(None);
    };
    let mut backup_urls = Vec::new();
    for (url, ..) in candidates.iter().skip(1) {
        let text = url.to_string();
        if !backup_urls.contains(&text) {
            backup_urls.push(text);
        }
    }
    let thumb_url = page
        .page_pic
        .as_deref()
        .and_then(|raw| normalize_media_url(raw, base))
        .map(|url| url.to_string());
    Ok(Some(MediaItem::video(
        primary_url.to_string(),
        thumb_url,
        width.unwrap_or(0),
        height.unwrap_or(0),
        duration.or(media_info.duration),
        backup_urls,
    )))
}

fn quality_score(label: &str, raw_url: &str) -> u32 {
    if let Some(score) = first_number(label) {
        return score;
    }
    let lower = raw_url.to_ascii_lowercase();
    if let Some(index) = lower.find("label=") {
        let value = &lower[index + 6..];
        if let Some(score) = first_number(value) {
            return score;
        }
        if value.contains("uhd") || value.contains("4k") {
            return 2160;
        }
        if value.contains("1080") {
            return 1080;
        }
        if value.contains("720") {
            return 720;
        }
        if value.contains("hd") {
            return 480;
        }
    }
    if lower.contains("2160") || lower.contains("4k") {
        2160
    } else if lower.contains("1080") {
        1080
    } else if lower.contains("720") {
        720
    } else if lower.contains("480") {
        480
    } else {
        0
    }
}

fn first_number(value: &str) -> Option<u32> {
    let start = value.find(|ch: char| ch.is_ascii_digit())?;
    let digits: String = value[start..]
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn pic_url(pic: Option<&Pic>, base: &Url) -> Option<Url> {
    pic.and_then(|pic| pic.url.as_deref())
        .and_then(|raw| normalize_media_url(raw, base))
}

fn has_raw_pic_url(pic: Option<&Pic>) -> bool {
    pic.and_then(|pic| pic.url.as_deref())
        .is_some_and(|url| !url.trim().is_empty())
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
    use crate::model::MediaKind;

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
        tracing::debug!(host, "skipping unreviewed Weibo media host");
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

fn strip_html_fragment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode_html_entities(&out)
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
        assert!(is_reviewed_media_host("wx1.sinaimg.cn"));
        assert!(is_reviewed_media_host("f.video.weibocdn.com"));
        assert!(is_reviewed_media_host("g.us.sinaimg.cn"));
        assert!(is_reviewed_media_host("video.weibo.com"));
        assert!(!is_reviewed_media_host("evil.example.com"));
        assert!(!is_reviewed_media_host("sinaimg.cn.evil.test"));
    }

    #[test]
    fn strips_html_and_decodes_entities() {
        let text = strip_html_fragment("<a href=\"//s.weibo.com\">#话题#</a> A &amp; B");
        assert_eq!(text, "#话题# A & B");
    }

    #[test]
    fn normalizes_media_urls() {
        let base = Url::parse("https://weibo.com/detail/RxXcJu4Fb").unwrap();
        let url = normalize_media_url("//wx1.sinaimg.cn/large/a.jpg#frag", &base).unwrap();
        assert_eq!(url.as_str(), "https://wx1.sinaimg.cn/large/a.jpg");
        let url = normalize_media_url("http://f.video.weibocdn.com/v.mp4", &base).unwrap();
        assert_eq!(url.as_str(), "https://f.video.weibocdn.com/v.mp4");
        assert!(normalize_media_url("https://evil.example.com/a.jpg", &base).is_none());
        assert!(normalize_media_url("javascript:alert(1)", &base).is_none());
    }
}
