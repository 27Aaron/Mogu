//! Extract Bilibili share URLs and target identifiers (video, dynamic, audio, international).

use regex::Regex;
use url::Url;

use crate::{
    Error, Result,
    url::{CleanPolicy, clean_tracking_params, trim_url_candidate},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum VideoId {
    Bvid(String),
    Aid(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BiliTarget {
    Video(VideoId),
    Dynamic(String),
    Audio(u64),
    International(Url),
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    static BILI_URL_PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static SHORT_PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();

    let trimmed = input.trim();
    if !trimmed.contains("://") && is_standalone_bvid(trimmed) {
        return Url::parse(&format!("https://www.bilibili.com/video/{trimmed}"))
            .map_err(|_| Error::UnsupportedUrl);
    }

    let bili = BILI_URL_PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:(?:www|m|t|mall)\.)?bilibili\.(?:com|tv)/[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant Bilibili URL regex must compile")
    });
    let short = SHORT_PATTERN.get_or_init(|| {
        Regex::new(r#"(?i)https?://(?:b23\.tv|bili2233\.cn)/[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#)
            .expect("constant Bilibili short link regex must compile")
    });

    for matched in bili.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        normalize_https(&mut url);
        if normalize_bilibili_host(&mut url) && parse_target(&url).is_ok() {
            return Ok(clean_tracking_params(&url, CleanPolicy::SHARE_PAGE));
        }
    }
    for matched in short.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        if let Ok(mut url) = Url::parse(candidate) {
            normalize_https(&mut url);
            if is_short_link_host(&url) && url.path().len() > 1 {
                return Ok(url);
            }
        }
    }
    Err(Error::UnsupportedUrl)
}

fn normalize_https(url: &mut Url) {
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
}

fn normalize_bilibili_host(url: &mut Url) -> bool {
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    if host == "m.bilibili.tv" {
        let _ = url.set_host(Some("www.bilibili.tv"));
    }
    true
}

/// Strips an optional BCP-47 locale prefix such as `/en/` or `/zh-Hans/` before
/// `/video/`, `/opus/`, `/audio/`, `/dynamic/`, or `/play/`.
pub(super) fn strip_locale_prefix(path: &str) -> &str {
    static LOCALE_PREFIX: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = LOCALE_PREFIX.get_or_init(|| {
        Regex::new(r"^/[A-Za-z]{2,3}(?:-[A-Za-z]{2,4})?/(?:video|opus|audio|dynamic|play)/")
            .expect("constant locale regex must compile")
    });
    if let Some(m) = regex.find(path) {
        // Keep the leading slash before the section name (`video/`, `opus/`, ...).
        let second_slash = path[1..m.end()].find('/').map(|idx| idx + 1).unwrap_or(0);
        &path[second_slash..]
    } else {
        path
    }
}

pub(super) fn parse_target(url: &Url) -> Result<BiliTarget> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return Err(Error::UnsupportedUrl);
    }
    let host = url
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or(Error::UnsupportedUrl)?;
    if host.ends_with('.') || is_short_link_host(url) {
        return Err(Error::UnsupportedUrl);
    }
    if host == "mall.bilibili.com" {
        return Err(Error::UnsupportedContent("不支援嗶哩嗶哩商品頁面".into()));
    }

    if matches!(
        host.as_str(),
        "www.bilibili.tv" | "bilibili.tv" | "m.bilibili.tv"
    ) {
        let path = strip_locale_prefix(url.path());
        let valid_intl = path
            .strip_prefix("/video/")
            .and_then(|rest| rest.split('/').next())
            .is_some_and(is_digits)
            || path
                .strip_prefix("/play/")
                .map(|rest| {
                    let mut parts = rest.split('/');
                    parts.next().is_some_and(is_digits) && parts.next().is_some_and(is_digits)
                })
                .unwrap_or(false);
        if valid_intl {
            let mut normalized = url.clone();
            let _ = normalized.set_host(Some("www.bilibili.tv"));
            return Ok(BiliTarget::International(normalized));
        }
        return Err(Error::UnsupportedUrl);
    }

    if !matches!(
        host.as_str(),
        "www.bilibili.com" | "bilibili.com" | "m.bilibili.com" | "t.bilibili.com"
    ) {
        return Err(Error::UnsupportedUrl);
    }

    let path = strip_locale_prefix(url.path());
    if path.starts_with("/bangumi/") {
        return Err(Error::UnsupportedContent(
            "不支援嗶哩嗶哩番劇與影視頁面".into(),
        ));
    }

    if let Some(rest) = path.strip_prefix("/audio/au") {
        let sid_str = rest.split('/').next().unwrap_or_default();
        if let Ok(sid) = sid_str.parse::<u64>()
            && sid > 0
        {
            return Ok(BiliTarget::Audio(sid));
        }
        return Err(Error::UnsupportedUrl);
    }

    if let Some(dyn_id) = extract_dynamic_id(&host, path) {
        return Ok(BiliTarget::Dynamic(dyn_id));
    }

    if let Ok(video_id) = parse_video_id_from_path(path) {
        return Ok(BiliTarget::Video(video_id));
    }

    Err(Error::UnsupportedUrl)
}

fn extract_dynamic_id(host: &str, path: &str) -> Option<String> {
    let candidate = if host == "t.bilibili.com" {
        path.trim_start_matches('/').split('/').next()
    } else if let Some(rest) = path.strip_prefix("/opus/") {
        rest.split('/').next()
    } else if let Some(rest) = path.strip_prefix("/dynamic/") {
        rest.split('/').next()
    } else {
        path.trim_start_matches('/').split('/').next()
    }?;

    if (18..=19).contains(&candidate.len()) && is_digits(candidate) {
        Some(candidate.to_owned())
    } else {
        None
    }
}

#[cfg(test)]
pub(super) fn parse_video_id(url: &Url) -> Result<VideoId> {
    match parse_target(url)? {
        BiliTarget::Video(id) => Ok(id),
        _ => Err(Error::UnsupportedUrl),
    }
}

fn parse_video_id_from_path(path: &str) -> Result<VideoId> {
    let Some(id) = path
        .strip_prefix("/video/")
        .and_then(|rest| rest.split('/').next())
    else {
        return Err(Error::UnsupportedUrl);
    };
    if is_valid_bvid(id) {
        return Ok(VideoId::Bvid(id.to_owned()));
    }
    if let Some(aid) = id
        .strip_prefix("av")
        .or_else(|| id.strip_prefix("AV"))
        .and_then(|value| value.parse().ok())
    {
        return Ok(VideoId::Aid(aid));
    }
    Err(Error::UnsupportedUrl)
}

/// Shape rule for a Bvid. Upstream payloads must pass it too before their id is
/// interpolated into a canonical URL.
pub(super) fn is_valid_bvid(id: &str) -> bool {
    id.starts_with("BV")
        && (6..=64).contains(&id.len())
        && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn is_standalone_bvid(id: &str) -> bool {
    (id.starts_with("BV") || id.starts_with("bv"))
        && (10..=24).contains(&id.len())
        && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn is_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

pub(super) fn page_from_url(url: &Url) -> Result<Option<usize>> {
    let mut page = None;
    for (key, value) in url.query_pairs() {
        if !key.eq_ignore_ascii_case("p") {
            continue;
        }
        if page.is_some() {
            return Err(Error::UnsupportedUrl);
        }
        page = Some(
            value
                .parse::<usize>()
                .ok()
                .filter(|page| *page > 0)
                .ok_or(Error::UnsupportedUrl)?,
        );
    }
    Ok(page)
}

pub(super) fn is_short_link_host(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("b23.tv") || host.eq_ignore_ascii_case("bili2233.cn")
    })
}

/// Strips optional locale prefixes before delegating a bilibili.com URL to `yt-dlp`.
pub(super) fn ytdlp_url(url: &Url) -> Url {
    let mut cleaned = url.clone();
    let stripped = strip_locale_prefix(cleaned.path()).to_owned();
    cleaned.set_path(&stripped);
    cleaned
}

/// Classifies one hop of a `b23.tv` / `bili2233.cn` redirect chain.
pub(super) fn short_link_hop(url: &mut Url) -> Result<bool> {
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    if !is_short_link_host(url) {
        return Ok(false);
    }
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return Err(Error::UpstreamChanged);
    }
    Ok(true)
}
