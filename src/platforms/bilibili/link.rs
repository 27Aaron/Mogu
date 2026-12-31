use std::sync::OnceLock;

use regex::Regex;
use url::Url;

use crate::{
    error::{Error, Result},
    url::extract_url_candidates,
};

const ALLOWED_PAGE_HOSTS: &[&str] = &[
    "www.bilibili.com",
    "bilibili.com",
    "m.bilibili.com",
    "t.bilibili.com",
    "b23.tv",
    "bili2233.cn",
];
const SHORT_HOSTS: &[&str] = &["b23.tv", "bili2233.cn"];

const XOR_CODE: u64 = 23442827791579;
const MASK_CODE: u64 = 2251799813685247;
const MAX_AID: u64 = 1 << 51;
const ALPHABET: &[u8; 58] = b"FcwAPNKTMug3GV5Lj7EJnHpWsx4tb8haYeviqBz6rkCy12mUSDQX9RdoZf";
const ENCODE_MAP: [usize; 9] = [8, 7, 0, 5, 1, 3, 2, 4, 6];
const DECODE_MAP: [usize; 9] = [6, 4, 2, 3, 1, 5, 0, 7, 8];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BilibiliRef {
    Video {
        bvid: String,
        page: Option<u32>,
        url: Url,
    },
    Opus {
        id: String,
        url: Url,
    },
    Audio {
        sid: String,
        url: Url,
    },
    Short {
        url: Url,
    },
}

impl BilibiliRef {
    pub fn into_url(self) -> Url {
        match self {
            Self::Video { url, .. } | Self::Opus { url, .. } | Self::Audio { url, .. } => url,
            Self::Short { url } => url,
        }
    }
}

/// Extract the first valid Bilibili URL from share text or a URL.
pub fn extract(input: &str) -> Result<Url> {
    let candidates = extract_url_candidates(input);
    let had_candidates = !candidates.is_empty();
    for candidate in candidates {
        let Ok(url) = Url::parse(&candidate) else {
            continue;
        };
        if let Ok(target) = normalize(&url) {
            return Ok(target.into_url());
        }
    }
    if !had_candidates && let Some(bvid) = bare_bvid(input) {
        let url = Url::parse(&format!("https://www.bilibili.com/video/{bvid}"))
            .map_err(|_| Error::UnsupportedUrl(input.to_string()))?;
        return Ok(url);
    }
    let preview: String = input.trim().chars().take(60).collect();
    Err(Error::UnsupportedUrl(preview))
}

pub fn normalize(url: &Url) -> Result<BilibiliRef> {
    let url = normalize_https(url)?;
    let host = url
        .host_str()
        .ok_or_else(|| Error::UnsupportedUrl(url.to_string()))?
        .to_ascii_lowercase();
    if !ALLOWED_PAGE_HOSTS.contains(&host.as_str()) {
        return Err(unsupported(&url));
    }

    if SHORT_HOSTS.contains(&host.as_str()) {
        let code = url
            .path()
            .split('/')
            .find(|segment| !segment.is_empty())
            .ok_or_else(|| unsupported(&url))?;
        if !valid_short_code(code) {
            return Err(unsupported(&url));
        }
        let short = Url::parse(&format!("https://{host}/{code}")).map_err(|_| unsupported(&url))?;
        return Ok(BilibiliRef::Short { url: short });
    }

    let segments: Vec<&str> = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();

    if host == "t.bilibili.com" {
        let Some(id) = segments.first().copied() else {
            return Err(unsupported(&url));
        };
        return opus_target(id, &url);
    }

    let start = if segments.len() >= 2
        && is_locale(segments[0])
        && matches!(segments[1], "video" | "opus" | "audio")
    {
        1
    } else {
        0
    };
    let Some(kind) = segments.get(start).copied() else {
        return Err(unsupported(&url));
    };
    let Some(id) = segments.get(start + 1).copied() else {
        return Err(unsupported(&url));
    };

    match kind {
        "video" => video_target(id, &url),
        "opus" => opus_target(id, &url),
        "audio" => audio_target(id, &url),
        _ => Err(unsupported(&url)),
    }
}

fn video_target(id: &str, original: &Url) -> Result<BilibiliRef> {
    let bvid = if id.starts_with("BV") || id.starts_with("bv") {
        let normalized = format!("BV{}", &id[2..]);
        if !valid_bvid(&normalized) {
            return Err(unsupported(original));
        }
        normalized
    } else if id.len() > 2
        && id
            .get(..2)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("av"))
    {
        let digits = &id[2..];
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(unsupported(original));
        }
        let aid: u64 = digits.parse().map_err(|_| unsupported(original))?;
        av2bv(aid)
    } else {
        return Err(unsupported(original));
    };

    let page = query_u32(original, "p").filter(|page| *page > 1);
    let url = match page {
        Some(page) => Url::parse(&format!("https://www.bilibili.com/video/{bvid}?p={page}")),
        None => Url::parse(&format!("https://www.bilibili.com/video/{bvid}")),
    }
    .map_err(|_| unsupported(original))?;
    Ok(BilibiliRef::Video { bvid, page, url })
}

fn opus_target(id: &str, original: &Url) -> Result<BilibiliRef> {
    if !(15..=25).contains(&id.len()) || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(unsupported(original));
    }
    let url = Url::parse(&format!("https://www.bilibili.com/opus/{id}"))
        .map_err(|_| unsupported(original))?;
    Ok(BilibiliRef::Opus {
        id: id.to_owned(),
        url,
    })
}

fn audio_target(id: &str, original: &Url) -> Result<BilibiliRef> {
    let Some(sid) = id.strip_prefix("au") else {
        return Err(unsupported(original));
    };
    if sid.is_empty() || !sid.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(unsupported(original));
    }
    let url = Url::parse(&format!("https://www.bilibili.com/audio/au{sid}"))
        .map_err(|_| unsupported(original))?;
    Ok(BilibiliRef::Audio {
        sid: sid.to_owned(),
        url,
    })
}

fn query_u32(url: &Url, name: &str) -> Option<u32> {
    let mut found = None;
    for (key, value) in url.query_pairs() {
        if key == name {
            if found.is_some() {
                return None;
            }
            found = value.parse().ok();
            if found == Some(0) {
                found = None;
            }
        }
    }
    found
}

fn is_locale(segment: &str) -> bool {
    (2..=8).contains(&segment.len())
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphabetic() || byte == b'-')
}

fn valid_bvid(bvid: &str) -> bool {
    bvid.starts_with("BV")
        && (12..=18).contains(&bvid.len())
        && bvid[2..].bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn valid_short_code(code: &str) -> bool {
    (1..=64).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn bare_bvid(input: &str) -> Option<String> {
    static BV_RE: OnceLock<Regex> = OnceLock::new();
    let pattern = BV_RE.get_or_init(|| {
        Regex::new(r"(?i)BV[0-9A-Za-z]{10,16}").expect("constant BV regex must compile")
    });
    let matched = pattern.find(input)?.as_str();
    let normalized = format!("BV{}", &matched[2..]);
    valid_bvid(&normalized).then_some(normalized)
}

fn normalize_https(url: &Url) -> Result<Url> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(unsupported(url));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(unsupported(url));
    }
    if url.port().is_some_and(|port| port != 443) {
        return Err(unsupported(url));
    }
    let host = url.host_str().ok_or_else(|| unsupported(url))?;
    if host.is_empty() || host.ends_with('.') {
        return Err(unsupported(url));
    }
    let mut normalized = url.clone();
    if normalized.scheme() != "https" {
        normalized
            .set_scheme("https")
            .map_err(|_| unsupported(url))?;
    }
    normalized.set_fragment(None);
    Ok(normalized)
}

pub fn av2bv(aid: u64) -> String {
    let mut tmp = (MAX_AID | aid) ^ XOR_CODE;
    let mut bvid = [b' '; 9];
    for map_index in ENCODE_MAP {
        bvid[map_index] = ALPHABET[(tmp % ALPHABET.len() as u64) as usize];
        tmp /= ALPHABET.len() as u64;
    }
    let encoded = String::from_utf8(bvid.to_vec()).unwrap_or_default();
    format!("BV1{encoded}")
}

pub fn bv2av(bvid: &str) -> Option<u64> {
    if !valid_bvid(bvid) {
        return None;
    }
    let body = bvid.get(3..)?.as_bytes();
    if body.len() != 9 {
        return None;
    }
    let mut tmp = 0u64;
    for map_index in DECODE_MAP {
        let byte = *body.get(map_index)?;
        let index = ALPHABET.iter().position(|candidate| *candidate == byte)? as u64;
        tmp = tmp.checked_mul(ALPHABET.len() as u64)?.checked_add(index)?;
    }
    Some((tmp & MASK_CODE) ^ XOR_CODE)
}

/// Whether a redirected page URL stays on a reviewed Bilibili host.
pub fn is_allowed_page_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    ALLOWED_PAGE_HOSTS.contains(&host.as_str())
}

fn unsupported(url: &Url) -> Error {
    Error::UnsupportedUrl(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalized(input: &str) -> String {
        let url = Url::parse(input).unwrap();
        normalize(&url).unwrap().into_url().to_string()
    }

    #[test]
    fn normalizes_video_urls() {
        assert_eq!(
            normalized("https://www.bilibili.com/video/BV1R6NFzXE1H"),
            "https://www.bilibili.com/video/BV1R6NFzXE1H"
        );
        assert_eq!(
            normalized("https://m.bilibili.com/video/BV1R6NFzXE1H?p=2&spm_id_from=333.999"),
            "https://www.bilibili.com/video/BV1R6NFzXE1H?p=2"
        );
        assert_eq!(
            normalized("https://www.bilibili.com/video/BV1R6NFzXE1H?p=1"),
            "https://www.bilibili.com/video/BV1R6NFzXE1H"
        );
        assert_eq!(
            normalized("https://www.bilibili.com/en/video/BV1R6NFzXE1H/"),
            "https://www.bilibili.com/video/BV1R6NFzXE1H"
        );
        assert_eq!(
            normalized("https://www.bilibili.com/video/av116203896969970"),
            "https://www.bilibili.com/video/BV1R6NFzXE1H"
        );
    }

    #[test]
    fn normalizes_opus_audio_and_short_urls() {
        assert_eq!(
            normalized("https://www.bilibili.com/opus/1283104301977174032"),
            "https://www.bilibili.com/opus/1283104301977174032"
        );
        assert_eq!(
            normalized("https://t.bilibili.com/1283104301977174032"),
            "https://www.bilibili.com/opus/1283104301977174032"
        );
        assert_eq!(
            normalized("https://www.bilibili.com/audio/au2854883"),
            "https://www.bilibili.com/audio/au2854883"
        );
        assert_eq!(
            normalized("https://b23.tv/abc123?share_source=copy_web"),
            "https://b23.tv/abc123"
        );
        assert_eq!(
            normalized("https://bili2233.cn/abc123"),
            "https://bili2233.cn/abc123"
        );
    }

    #[test]
    fn extracts_from_share_text_and_bare_bvid() {
        assert_eq!(
            extract(
                "【视频】 https://www.bilibili.com/video/BV1R6NFzXE1H?share_source=copy_web，好看"
            )
            .unwrap()
            .as_str(),
            "https://www.bilibili.com/video/BV1R6NFzXE1H"
        );
        assert_eq!(
            extract("https://b23.tv/abc123").unwrap().as_str(),
            "https://b23.tv/abc123"
        );
        assert_eq!(
            extract(" BV1R6NFzXE1H ").unwrap().as_str(),
            "https://www.bilibili.com/video/BV1R6NFzXE1H"
        );
    }

    #[test]
    fn converts_bv_and_av() {
        assert_eq!(av2bv(116203896969970), "BV1R6NFzXE1H");
        assert_eq!(bv2av("BV1R6NFzXE1H"), Some(116203896969970));
        assert_eq!(bv2av("not-a-bvid"), None);
    }

    #[test]
    fn rejects_unsupported_urls() {
        for input in [
            "https://evil-bilibili.com/video/BV1R6NFzXE1H",
            "https://www.bilibili.com.evil.test/video/BV1R6NFzXE1H",
            "https://www.bilibili.com/bangumi/play/ep123456",
            "https://mall.bilibili.com/detail.html",
            "https://space.bilibili.com/123456",
            "https://www.bilibili.com/audio/am10624",
            "https://www.bilibili.com/audio/home",
            "https://www.bilibili.com/video/notabvid",
            "https://b23.tv/",
        ] {
            assert!(extract(input).is_err(), "{input}");
        }
    }
}
