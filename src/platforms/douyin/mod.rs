use std::{borrow::Cow, sync::OnceLock};

use reqwest::{Client, RequestBuilder};
use url::Url;

use crate::{
    cookie::normalized_opt,
    error::{Error, Result},
    http::{HTML_ACCEPT, MAX_API_BYTES, api_client, follow_redirects, read_limited, with_headers},
    json::{Json, find_bytes_anchored},
    model::{MediaItem, MediaKind, PlatformId, Post, dedupe_media},
    platforms::{ParseRequest, impl_platform},
    url as u,
};

const HOSTS: &str =
    "douyin.com www.douyin.com m.douyin.com iesdouyin.com www.iesdouyin.com v.douyin.com";
const MOBILE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";
const PLAY_API: &str = "https://api.amemv.com/aweme/v1/play/";
const PLAY_FALLBACK_API: &str = "https://www.iesdouyin.com/aweme/v1/play/";

pub mod link {
    pub use super::{DouyinKind, DouyinRef, extract, is_allowed_page_host, normalize};
}
pub mod api {
    pub use super::{fetch_share_page, resolve_target};
}
pub mod parse {
    pub use super::{is_reviewed_media_host, parse_share_page};
}

#[derive(Debug, Default)]
pub struct DouyinPlatform;
impl DouyinPlatform {
    pub fn new() -> Self {
        Self
    }
}
impl_platform!(
    DouyinPlatform,
    PlatformId::Douyin,
    &["视频", "图文"],
    "https://www.douyin.com",
    resolve_dy
);

async fn resolve_dy(_: &DouyinPlatform, url: Url, req: &ParseRequest) -> Result<Post> {
    let c = api_client(req.proxy.clone())?;
    let t = resolve_target(&c, normalize(&url)?, req.cookie.clone()).await?;
    let html = fetch_share_page(&c, &t, req.cookie.clone()).await?;
    match t {
        DouyinRef::Aweme { id, .. } => parse_share_page(&html, &id),
        DouyinRef::Short { .. } => Err(Error::UpstreamChanged),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DouyinKind {
    Video,
    Note,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DouyinRef {
    Aweme {
        id: String,
        kind: DouyinKind,
        url: Url,
    },
    Short {
        url: Url,
    },
}
impl DouyinRef {
    pub fn into_url(self) -> Url {
        match self {
            Self::Aweme { url, .. } | Self::Short { url } => url,
        }
    }
}

pub fn is_allowed_page_host(h: &str) -> bool {
    u::host_matches(h, HOSTS, "")
}
pub fn extract(input: &str) -> Result<Url> {
    u::extract_with(input, normalize, DouyinRef::into_url)
}

#[inline]
fn parse_parts<'a>(
    host: &str,
    path: &'a str,
    query: &'a str,
) -> Option<(Option<DouyinKind>, &'a str)> {
    if !is_allowed_page_host(host) {
        return None;
    }
    if host.eq_ignore_ascii_case("v.douyin.com") {
        return path
            .split('/')
            .find(|s| !s.is_empty())
            .filter(|c| u::valid_short_code(c))
            .map(|c| (None, c));
    }
    if path.starts_with("/share/user") || path.starts_with("/qishui") {
        return None;
    }
    if !query.is_empty() {
        for name in ["modal_id", "vid"] {
            if let Some(id) = u::query_param(query, name).filter(|v| valid_id(v)) {
                return Some((Some(DouyinKind::Unknown), id));
            }
        }
    }
    let mut s = path.split('/').filter(|p| !p.is_empty());
    let (a, b, c, d) = (s.next(), s.next(), s.next(), s.next());
    if d.is_some() {
        return None;
    }
    let (kind, id) = match (a, b, c) {
        (Some("video" | "shipin"), Some(id), None) | (Some("share"), Some("video"), Some(id)) => {
            (DouyinKind::Video, id)
        }
        (Some("note"), Some(id), None) | (Some("share"), Some("note"), Some(id)) => {
            (DouyinKind::Note, id)
        }
        _ => return None,
    };
    valid_id(id).then_some((Some(kind), id))
}

#[inline]
pub(crate) fn valid_parts(h: &str, p: &str, q: &str) -> bool {
    parse_parts(h, p, q).is_some()
}

pub fn normalize(url: &Url) -> Result<DouyinRef> {
    let bad = || Error::UnsupportedUrl(url.to_string());
    let host = u::validate_http_url(url)?;
    match parse_parts(host, url.path(), url.query().unwrap_or("")).ok_or_else(bad)? {
        (None, c) => Ok(DouyinRef::Short {
            url: Url::parse(&format!("https://v.douyin.com/{c}/")).map_err(|_| bad())?,
        }),
        (Some(kind), id) => {
            let sec = if kind == DouyinKind::Note {
                "note"
            } else {
                "video"
            };
            let url =
                Url::parse(&format!("https://www.douyin.com/{sec}/{id}")).map_err(|_| bad())?;
            Ok(DouyinRef::Aweme {
                id: id.into(),
                kind,
                url,
            })
        }
    }
}

fn valid_id(id: &str) -> bool {
    (10..=25).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

pub async fn resolve_target(c: &Client, t: DouyinRef, ck: Option<String>) -> Result<DouyinRef> {
    let DouyinRef::Short { url } = t else {
        return Ok(t);
    };
    let ck = normalized_opt(ck.as_deref());
    let (fin, _) = follow_redirects(url, 5, is_allowed_page_host, |u| {
        share_req(c, u, ck.as_deref())
    })
    .await?;
    match normalize(&fin) {
        Ok(a @ DouyinRef::Aweme { .. }) => Ok(a),
        _ => Err(Error::NotFound),
    }
}

pub async fn fetch_share_page(c: &Client, t: &DouyinRef, ck: Option<String>) -> Result<String> {
    let DouyinRef::Aweme { id, kind, .. } = t else {
        return Err(Error::UpstreamChanged);
    };
    let sec = if *kind == DouyinKind::Note {
        "note"
    } else {
        "video"
    };
    let url = Url::parse(&format!("https://www.iesdouyin.com/share/{sec}/{id}/"))
        .map_err(|_| Error::UpstreamChanged)?;
    let ck = normalized_opt(ck.as_deref());
    let (_, resp) = follow_redirects(url, 2, is_allowed_page_host, |u| {
        share_req(c, u, ck.as_deref())
    })
    .await?;
    String::from_utf8(read_limited(resp, MAX_API_BYTES).await?).map_err(|_| Error::UpstreamChanged)
}

fn share_req(c: &Client, url: Url, ck: Option<&str>) -> RequestBuilder {
    with_headers(
        c.get(url),
        &[
            ("accept", HTML_ACCEPT),
            ("accept-language", "zh-CN,zh;q=0.9"),
            ("referer", "https://www.iesdouyin.com/"),
            ("user-agent", MOBILE_UA),
        ],
        ck,
    )
}

pub fn is_reviewed_media_host(h: &str) -> bool {
    u::host_matches(
        h,
        "api.amemv.com www.iesdouyin.com",
        "douyinpic.com douyinvod.com zjcdn.com",
    )
}
fn base_url() -> &'static Url {
    static BASE: OnceLock<Url> = OnceLock::new();
    BASE.get_or_init(|| Url::parse("https://www.douyin.com/").expect("base URL"))
}

pub fn parse_share_page(html: &str, id: &str) -> Result<Post> {
    let b = html.as_bytes();
    let start = find_bytes_anchored(b, b"window._ROUTER_DATA", 6).ok_or(Error::UpstreamChanged)?;
    let rest = &b[start + 19..];
    let brace = rest
        .iter()
        .position(|&c| c == b'{')
        .ok_or(Error::UpstreamChanged)?;
    let ld = Json::from_object_prefix(&rest[brace..])
        .ok_or(Error::UpstreamChanged)?
        .get("loaderData");
    let [filters, items, status_code] = find_video_info(ld.0)
        .ok_or(Error::UpstreamChanged)?
        .pick("filter_list item_list status_code");
    let f = filters.first();
    if f.is_some() {
        let parts: Vec<_> = f
            .pick::<5>("filter_reason detail_msg notice reason msg")
            .into_iter()
            .filter_map(Json::as_str)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        return Err(Error::ContentUnavailable(if parts.is_empty() {
            "作品不可用".into()
        } else {
            parts.join(": ")
        }));
    }
    let Some(item) = items.first().obj() else {
        let code = status_code.as_i64().unwrap_or(0);
        return Err(if code != 0 {
            Error::ContentUnavailable(format!("作品不可用 (status_code={code})"))
        } else {
            Error::NotFound
        });
    };
    let [desc, author, aweme_id, imgs, post_info, video] =
        item.pick("desc author aweme_id images image_post_info video");
    let content = u::normalize_newlines(&desc.as_str().unwrap_or_default())
        .trim()
        .to_owned();
    let aid = aweme_id.non_empty().unwrap_or_else(|| id.to_owned());
    let mut media = if imgs.first().is_some() {
        parse_images(imgs, false)
    } else if post_info.get("images").first().is_some() {
        parse_images(post_info.get("images"), true)
    } else {
        Vec::new()
    };
    if media.is_empty()
        && let Some(m) = video.obj().and_then(video_media)
    {
        media.push(m);
    }
    dedupe_media(&mut media);
    if media.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let sec = if media
        .iter()
        .any(|m| matches!(m.kind, MediaKind::Image | MediaKind::LivePhoto))
    {
        "note"
    } else {
        "video"
    };
    let (raw, nick) = (
        format!("https://www.douyin.com/{sec}/{aid}"),
        author.get("nickname").non_empty(),
    );
    Ok(Post::build(
        PlatformId::Douyin,
        aid,
        content,
        raw,
        nick,
        media,
    ))
}

fn find_video_info(b: &[u8]) -> Option<Json<'_>> {
    let check = |pos: usize| -> Option<Option<Json<'_>>> {
        if b[pos] == b'<' && b[pos..].starts_with(b"</script>") {
            return Some(None);
        }
        if b[pos] == b'R' && pos >= 10 && b.get(pos - 10..pos + 4) == Some(b"\"videoInfoRes\"") {
            let mut j = pos + 4;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if b.get(j) == Some(&b':')
                && let Some(o) = Json::from_object_prefix(&b[j + 1..])
            {
                return Some(Some(o));
            }
        }
        None
    };
    let mut base = 0;
    for chunk in b.as_chunks::<32>().0 {
        let mut hit = false;
        for &c in chunk {
            hit |= (c == b'R') | (c == b'<');
        }
        if hit {
            for (k, &c) in chunk.iter().enumerate() {
                if (c == b'R' || c == b'<')
                    && let Some(res) = check(base + k)
                {
                    return res;
                }
            }
        }
        base += 32;
    }
    (base..b.len()).find_map(check).flatten()
}

fn parse_images(imgs: Json<'_>, unwrap: bool) -> Vec<MediaItem> {
    let (base, mut out) = (base_url(), Vec::new());
    for img in imgs.elems() {
        let [disp, vid] = img.pick("display_image video");
        let [ulist, w, h] = (if unwrap { disp.or(img) } else { img }).pick("url_list width height");
        let mut urls = norm_list(ulist, base);
        let Some(primary) = urls.pop() else { continue };
        let (w, h) = (w.u32_or0(), h.u32_or0());
        let mut m = if let Some(vm) = vid.obj().and_then(video_media) {
            let mut lp = MediaItem::live_photo(
                primary,
                vm.url,
                vm.thumb_url,
                if w > 0 { w } else { vm.width },
                if h > 0 { h } else { vm.height },
            );
            lp.duration = vm.duration;
            lp
        } else {
            MediaItem::image(primary, None, w, h)
        };
        m.backup_urls = urls;
        out.push(m);
    }
    out
}

fn video_media(video: Json<'_>) -> Option<MediaItem> {
    let base = base_url();
    let [play_addr, bit_rate, cover, w, h, dur] =
        video.pick("play_addr bit_rate cover width height duration");
    let mut urls = Vec::with_capacity(8);
    if let Some(vid) = extract_video_id(play_addr, bit_rate) {
        for r in ["default", "1080p", "720p", "540p", "480p"] {
            push_uniq(&mut urls, build_play_url(PLAY_API, &vid, r));
        }
        push_uniq(&mut urls, build_play_url(PLAY_FALLBACK_API, &vid, "1080p"));
    }
    let mut push_addr = |addr: Json<'_>| {
        for raw in addr.get("url_list").elems().filter_map(Json::as_str) {
            if !raw.contains("/playwm/")
                && !raw.contains("aweme.snssdk.com")
                && let Some(u) = u::normalize_media_url(&raw, base, is_reviewed_media_host)
            {
                push_uniq(&mut urls, u);
            }
        }
    };
    push_addr(play_addr);
    for b in bit_rate.elems() {
        push_addr(b.get("play_addr"));
    }
    if urls.is_empty() {
        return None;
    }
    let dur = dur.as_u64().filter(|&d| d > 0).map(|d| d as f64 / 1000.0);
    Some(MediaItem::video(
        urls.remove(0),
        norm_list(cover.get("url_list"), base).pop(),
        w.u32_or0(),
        h.u32_or0(),
        dur,
        urls,
    ))
}

fn extract_video_id<'a>(play_addr: Json<'a>, bit_rate: Json<'a>) -> Option<Cow<'a, str>> {
    let [uri, list] = play_addr.pick("uri url_list");
    if let Some(u) = uri.as_str().filter(|s| !s.is_empty()) {
        return Some(u);
    }
    for raw in list.elems().filter_map(Json::as_str) {
        if let Ok(url) = Url::parse(&raw)
            && let Some((_, v)) = url
                .query_pairs()
                .find(|(k, v)| k == "video_id" && !v.is_empty())
        {
            return Some(Cow::Owned(v.into_owned()));
        }
    }
    bit_rate
        .elems()
        .find_map(|b| b.get("play_addr").str("uri").filter(|s| !s.is_empty()))
}

fn build_play_url(ep: &str, vid: &str, ratio: &str) -> String {
    let enc: String = url::form_urlencoded::byte_serialize(vid.as_bytes()).collect();
    format!("{ep}?video_id={enc}&ratio={ratio}&line=0")
}

fn norm_list(list: Json<'_>, base: &Url) -> Vec<String> {
    let mut out = Vec::new();
    for raw in list.elems().filter_map(Json::as_str) {
        if let Some(u) = u::normalize_media_url(&raw, base, is_reviewed_media_host) {
            push_uniq(&mut out, u);
        }
    }
    out
}

fn push_uniq(urls: &mut Vec<String>, u: String) {
    if !urls.contains(&u) {
        urls.push(u);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn douyin_helpers_and_links() {
        for h in "p26-sign.douyinpic.com v95-bjb-se-yz-cold.douyinvod.com api.amemv.com"
            .split_whitespace()
        {
            assert!(is_reviewed_media_host(h));
        }
        for h in ["api.amemv.com.evil.test", "evil.example.com"] {
            assert!(!is_reviewed_media_host(h));
        }
        assert_eq!(
            build_play_url(PLAY_API, "v0d00fg10000d6nstvvog65v8tcarnug", "1080p"),
            "https://api.amemv.com/aweme/v1/play/?video_id=v0d00fg10000d6nstvvog65v8tcarnug&ratio=1080p&line=0"
        );
        let nm = |s| u::normalize_media_url(s, base_url(), is_reviewed_media_host);
        assert_eq!(
            nm("//p26-sign.douyinpic.com/a.jpg").as_deref(),
            Some("https://p26-sign.douyinpic.com/a.jpg")
        );
        assert!(nm("https://evil.example.com/a.jpg").is_none());
        let cases = "\
https://www.douyin.com/video/7615533976798727464=>https://www.douyin.com/video/7615533976798727464
https://www.douyin.com/note/7573703172079212729=>https://www.douyin.com/note/7573703172079212729
https://www.iesdouyin.com/share/video/7615533976798727464/=>https://www.douyin.com/video/7615533976798727464
https://www.iesdouyin.com/share/note/7573703172079212729/=>https://www.douyin.com/note/7573703172079212729
https://www.douyin.com/discover?modal_id=7615533976798727464=>https://www.douyin.com/video/7615533976798727464
https://www.douyin.com/user/abc?modal_id=7615533976798727464&from=x=>https://www.douyin.com/video/7615533976798727464
https://v.douyin.com/iABC123/=>https://v.douyin.com/iABC123/
http://www.douyin.com/video/7615533976798727464=>https://www.douyin.com/video/7615533976798727464
看看这个 https://www.douyin.com/video/7615533976798727464，不错=>https://www.douyin.com/video/7615533976798727464
口令 https://v.douyin.com/iABC123/ 复制打开=>https://v.douyin.com/iABC123/";
        for l in cases.lines() {
            let (a, b) = l.split_once("=>").unwrap();
            assert_eq!(extract(a).unwrap().as_str(), b, "{a}");
        }
        for bad in "https://evil-douyin.com/video/7615533976798727464 https://www.douyin.com.evil.test/video/7615533976798727464 https://www.douyin.com/share/user/MS4wLjABAAAA https://www.douyin.com/qishui/share/video/7615533976798727464 https://www.douyin.com/user/abc https://www.douyin.com/video/not-a-number https://v.douyin.com/".split_whitespace() {
            assert!(extract(bad).is_err(), "{bad}");
        }
    }
}
