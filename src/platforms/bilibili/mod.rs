use std::{
    borrow::Cow,
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

use reqwest::Client;
use tokio::sync::OnceCell;
use url::Url;

use crate::{
    cookie::normalized_opt,
    error::{Error, Result},
    http::{HTML_ACCEPT, api_client, follow_redirects, send_limited, with_headers},
    json::Json,
    model::{MediaItem, PlatformId, Post, PostKind, dedupe_media},
    platforms::{ParseRequest, impl_platform},
    url as u,
};

const HOSTS: &str =
    "www.bilibili.com bilibili.com m.bilibili.com t.bilibili.com b23.tv bili2233.cn";
const MIRRORS: &str = "upos-sz-mirrorcos.bilivideo.com upos-sz-mirrorali.bilivideo.com upos-sz-mirror08c.bilivideo.com upos-sz-mirror08h.bilivideo.com";
const API: &str = "https://api.bilibili.com";
const WEB: &str = "https://www.bilibili.com";
const REF: &str = "https://www.bilibili.com/";
const PLAY_QS: &str = "qn=127&fnver=0&fourk=1&gaia_source=&from_client=BROWSER&is_main_page=false&need_fragment=false&isGaiaAvoided=true&web_location=1315873&voice_balance=1";
const XOR: u64 = 23442827791579;
const MASK: u64 = 2251799813685247;
const ALPHA: &[u8; 58] = b"FcwAPNKTMug3GV5Lj7EJnHpWsx4tb8haYeviqBz6rkCy12mUSDQX9RdoZf";
const ENC: [usize; 9] = [8, 7, 0, 5, 1, 3, 2, 4, 6];
const DEC: [usize; 9] = [6, 4, 2, 3, 1, 5, 0, 7, 8];
const LUT: [u8; 128] = {
    let (mut t, mut i) = ([0xFFu8; 128], 0);
    while i < 58 {
        t[ALPHA[i] as usize] = i as u8;
        i += 1;
    }
    t
};

pub mod link {
    pub use super::{BilibiliRef, av2bv, bv2av, extract, is_allowed_page_host, normalize};
}
pub mod api {
    pub use super::{
        fetch_audio_info, fetch_audio_url, fetch_buvid, fetch_opus, fetch_playurl,
        fetch_video_view, resolve_target,
    };
}
pub mod parse {
    pub use super::{
        VideoMetadata, build_video_post, is_reviewed_media_host, parse_audio, parse_opus,
        parse_view,
    };
}

#[derive(Debug, Default)]
pub struct BilibiliPlatform {
    buvid: OnceCell<(String, String)>,
}
impl BilibiliPlatform {
    pub fn new() -> Self {
        Self::default()
    }
    async fn buvid(&self, c: &Client) -> Result<&(String, String)> {
        self.buvid.get_or_try_init(|| fetch_buvid(c)).await
    }
}
impl_platform!(
    BilibiliPlatform,
    PlatformId::Bilibili,
    &["视频", "动态", "音乐"],
    WEB,
    resolve_bili
);

async fn resolve_bili(this: &BilibiliPlatform, url: Url, req: &ParseRequest) -> Result<Post> {
    let (c, ck) = (api_client(req.proxy.clone())?, &req.cookie);
    match resolve_target(&c, normalize(&url)?, ck.clone()).await? {
        BilibiliRef::Video { bvid, page, url } => {
            let (view, bv) =
                tokio::try_join!(fetch_video_view(&c, &bvid, ck.clone()), this.buvid(&c))?;
            let meta = parse_view(&view, page)?;
            let (a, b) = tokio::join!(
                fetch_playurl(&c, &bvid, meta.cid, ck.clone(), bv, 1),
                fetch_playurl(&c, &bvid, meta.cid, ck.clone(), bv, 4048)
            );
            let (dp, sp) = match (a, b) {
                (Err(e), Err(_)) => return Err(e),
                (a, b) => (a.ok(), b.ok()),
            };
            build_video_post(meta, dp.as_deref(), sp.as_deref(), url.as_str())
        }
        BilibiliRef::Opus { id, .. } => parse_opus(
            &fetch_opus(&c, &id, ck.clone(), this.buvid(&c).await?).await?,
            &id,
        ),
        BilibiliRef::Audio { sid, .. } => {
            let (info, play) = tokio::try_join!(
                fetch_audio_info(&c, &sid, ck.clone()),
                fetch_audio_url(&c, &sid, ck.clone())
            )?;
            parse_audio(&info, &play, &sid)
        }
        BilibiliRef::Short { .. } => Err(Error::UpstreamChanged),
    }
}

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
            Self::Video { url, .. }
            | Self::Opus { url, .. }
            | Self::Audio { url, .. }
            | Self::Short { url } => url,
        }
    }
}

pub fn is_allowed_page_host(host: &str) -> bool {
    u::host_matches(host, HOSTS, "")
}
pub(crate) fn has_bare_bvid(input: &str) -> bool {
    find_bare_bvid(input).is_some()
}
pub(crate) fn extract_bare_bvid_url(input: &str) -> Option<Url> {
    Url::parse(&format!("{WEB}/video/BV{}", find_bare_bvid(input)?)).ok()
}

fn parse_parts<'a>(host: &str, path: &'a str) -> Option<(u8, &'a str)> {
    if !is_allowed_page_host(host) {
        return None;
    }
    let mut it = path.split('/').filter(|s| !s.is_empty());
    let (a, b, c) = (it.next()?, it.next(), it.next());
    if u::host_matches(host, "b23.tv bili2233.cn", "") {
        return u::valid_short_code(a).then_some((b's', a));
    }
    if host.eq_ignore_ascii_case("t.bilibili.com") {
        return valid_opus(a).then_some((b'o', a));
    }
    let is_loc =
        (2..=8).contains(&a.len()) && a.bytes().all(|x| x.is_ascii_alphabetic() || x == b'-');
    let (kind, id) = match (b, c) {
        (Some(b), Some(c)) if is_loc && matches!(b, "video" | "opus" | "audio") => (b, c),
        _ => (a, b?),
    };
    let tail = id.get(2..).unwrap_or("");
    match kind {
        "video" if (10..=16).contains(&tail.len()) && id[..2].eq_ignore_ascii_case("bv") => tail
            .bytes()
            .all(|x| x.is_ascii_alphanumeric())
            .then_some((b'b', tail)),
        "video" if !tail.is_empty() && id[..2].eq_ignore_ascii_case("av") => {
            (tail.bytes().all(|x| x.is_ascii_digit()) && tail.parse::<u64>().is_ok())
                .then_some((b'a', tail))
        }
        "opus" if valid_opus(id) => Some((b'o', id)),
        "audio" => id
            .strip_prefix("au")
            .filter(|s| !s.is_empty() && s.bytes().all(|x| x.is_ascii_digit()))
            .map(|s| (b'u', s)),
        _ => None,
    }
}

#[inline]
pub(crate) fn valid_parts(host: &str, path: &str) -> bool {
    parse_parts(host, path).is_some()
}

pub fn extract(input: &str) -> Result<Url> {
    let (mut had, mut found) = (false, None);
    u::scan_url_candidates(input, |s, sch| {
        had = true;
        found = u::parse_candidate_url(s, sch)
            .and_then(|u| normalize(&u).ok())
            .map(BilibiliRef::into_url);
        found.is_none()
    });
    found
        .or_else(|| (!had).then(|| extract_bare_bvid_url(input)).flatten())
        .ok_or_else(|| u::unsupported_preview(input))
}

pub fn normalize(url: &Url) -> Result<BilibiliRef> {
    let bad = || Error::UnsupportedUrl(url.to_string());
    let host = u::validate_http_url(url)?;
    let pu = |s: String| Url::parse(&s).map_err(|_| bad());
    match parse_parts(host, url.path()).ok_or_else(bad)? {
        (b's', c) => Ok(BilibiliRef::Short {
            url: pu(format!("https://{}/{c}", host.to_ascii_lowercase()))?,
        }),
        (b'o', id) => Ok(BilibiliRef::Opus {
            id: id.into(),
            url: pu(format!("{WEB}/opus/{id}"))?,
        }),
        (b'u', sid) => Ok(BilibiliRef::Audio {
            sid: sid.into(),
            url: pu(format!("{WEB}/audio/au{sid}"))?,
        }),
        (tag, t) => {
            let bvid = if tag == b'b' {
                format!("BV{t}")
            } else {
                av2bv(t.parse().map_err(|_| bad())?)
            };
            let page = u::query_param(url.query().unwrap_or(""), "p")
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|&p| p > 1);
            let raw = page.map_or_else(
                || format!("{WEB}/video/{bvid}"),
                |p| format!("{WEB}/video/{bvid}?p={p}"),
            );
            Ok(BilibiliRef::Video {
                bvid,
                page,
                url: pu(raw)?,
            })
        }
    }
}

fn valid_opus(id: &str) -> bool {
    (15..=25).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

fn find_bare_bvid(input: &str) -> Option<&str> {
    let b = input.as_bytes();
    for i in 0..b.len().saturating_sub(11) {
        if b[i..i + 2].eq_ignore_ascii_case(b"bv") {
            let n = b[i + 2..]
                .iter()
                .take(16)
                .take_while(|c| c.is_ascii_alphanumeric())
                .count();
            if n >= 10 {
                return Some(&input[i + 2..i + 2 + n]);
            }
        }
    }
    None
}

pub fn av2bv(aid: u64) -> String {
    let (mut tmp, mut buf) = (((1u64 << 51) | aid) ^ XOR, *b"BV1000000000");
    for idx in ENC {
        buf[3 + idx] = ALPHA[(tmp % 58) as usize];
        tmp /= 58;
    }
    String::from_utf8(buf.to_vec()).expect("ASCII BV")
}

pub fn bv2av(bvid: &str) -> Option<u64> {
    let body = (bvid.starts_with("BV")
        && bvid.len() == 12
        && bvid.as_bytes()[2..].iter().all(u8::is_ascii_alphanumeric))
    .then(|| &bvid.as_bytes()[3..])?;
    let mut tmp = 0u64;
    for idx in DEC {
        let v = *LUT.get(*body.get(idx)? as usize)?;
        if v == 0xFF {
            return None;
        }
        tmp = tmp.checked_mul(58)?.checked_add(v as u64)?;
    }
    Some((tmp & MASK) ^ XOR)
}

pub async fn resolve_target(c: &Client, t: BilibiliRef, ck: Option<String>) -> Result<BilibiliRef> {
    let BilibiliRef::Short { url } = t else {
        return Ok(t);
    };
    let ck = normalized_opt(ck.as_deref());
    let (fin, _) = follow_redirects(url, 5, is_allowed_page_host, |u| {
        with_headers(
            c.get(u),
            &[("accept", HTML_ACCEPT), ("referer", REF)],
            ck.as_deref(),
        )
    })
    .await?;
    match normalize(&fin) {
        Ok(
            t @ (BilibiliRef::Video { .. } | BilibiliRef::Opus { .. } | BilibiliRef::Audio { .. }),
        ) => Ok(t),
        _ => Err(Error::NotFound),
    }
}

pub async fn fetch_buvid(c: &Client) -> Result<(String, String)> {
    let b = api_get(c, &format!("{API}/x/frontend/finger/spi"), None, REF).await?;
    let [b3, b4] = Json::parse_object(&b)
        .ok_or(Error::UpstreamChanged)?
        .get("data")
        .pick("b_3 b_4");
    Ok((
        b3.non_empty().ok_or(Error::UpstreamChanged)?,
        b4.non_empty().ok_or(Error::UpstreamChanged)?,
    ))
}

pub async fn fetch_video_view(c: &Client, bvid: &str, ck: Option<String>) -> Result<Vec<u8>> {
    api_get(
        c,
        &format!("{API}/x/web-interface/view/detail?bvid={bvid}"),
        ck.as_deref(),
        REF,
    )
    .await
}

pub async fn fetch_playurl(
    c: &Client,
    bvid: &str,
    cid: u64,
    ck: Option<String>,
    bv: &(String, String),
    fnval: u32,
) -> Result<Vec<u8>> {
    api_get(
        c,
        &format!("{API}/x/player/playurl?bvid={bvid}&cid={cid}&fnval={fnval}&{PLAY_QS}"),
        Some(&merged_cookie(ck.as_deref(), bv)),
        REF,
    )
    .await
}

pub async fn fetch_opus(
    c: &Client,
    id: &str,
    ck: Option<String>,
    bv: &(String, String),
) -> Result<Vec<u8>> {
    let u = format!(
        "{API}/x/polymer/web-dynamic/v1/opus/detail?id={id}&features=itemOpusStyle,htmlNewStyle&timezone_offset=-480"
    );
    api_get(
        c,
        &u,
        Some(&merged_cookie(ck.as_deref(), bv)),
        &format!("{WEB}/opus/{id}"),
    )
    .await
}

pub async fn fetch_audio_info(c: &Client, sid: &str, ck: Option<String>) -> Result<Vec<u8>> {
    api_get(
        c,
        &format!("{WEB}/audio/music-service-c/web/song/info?sid={sid}"),
        ck.as_deref(),
        REF,
    )
    .await
}

pub async fn fetch_audio_url(c: &Client, sid: &str, ck: Option<String>) -> Result<Vec<u8>> {
    api_get(
        c,
        &format!("{API}/audio/music-service-c/web/url?sid={sid}"),
        ck.as_deref(),
        REF,
    )
    .await
}

async fn api_get(c: &Client, url: &str, ck: Option<&str>, referer: &str) -> Result<Vec<u8>> {
    let ck = normalized_opt(ck);
    send_limited(
        with_headers(
            c.get(url),
            &[
                ("accept", "application/json, text/plain, */*"),
                ("referer", referer),
            ],
            ck.as_deref(),
        ),
        false,
    )
    .await
}

fn merged_cookie(base: Option<&str>, bv: &(String, String)) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(b) = normalized_opt(base) {
        for (k, v) in b.split(';').filter_map(|p| p.trim().split_once('=')) {
            if !matches!(k.trim(), "buvid3" | "buvid4") {
                parts.push(format!("{}={}", k.trim(), v.trim()));
            }
        }
    }
    for (k, v) in [("buvid3", bv.0.as_str()), ("buvid4", bv.1.as_str())] {
        if !v.is_empty() {
            parts.push(format!("{k}={v}"));
        }
    }
    parts.push(format!(
        "b_nut={}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    ));
    parts.join("; ")
}

pub fn is_reviewed_media_host(h: &str) -> bool {
    u::host_matches(
        h,
        "",
        "bilivideo.com bilivideo.cn hdslb.com biliimg.com akamaized.net",
    )
}
fn base_url() -> &'static Url {
    static BASE: OnceLock<Url> = OnceLock::new();
    BASE.get_or_init(|| Url::parse(REF).expect("base URL"))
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

fn ok_root(payload: &[u8]) -> Result<Json<'_>> {
    let root = Json::parse_object(payload).ok_or(Error::UpstreamChanged)?;
    check_api_code(root)?;
    Ok(root)
}

pub fn parse_view(payload: &[u8], requested_page: Option<u32>) -> Result<VideoMetadata> {
    let view = ok_root(payload)?
        .get("data")
        .get("View")
        .obj()
        .ok_or(Error::UpstreamChanged)?;
    let [bvid, title, desc, pic, owner, cid, dur, dim, pages] =
        view.pick("bvid title desc pic owner cid duration dimension pages");
    let mut content = u::normalize_newlines(&desc.as_str().unwrap_or_default())
        .trim()
        .to_owned();
    if content == "-" {
        content.clear();
    }
    let req = requested_page.unwrap_or(1) as u64;
    let page = pages
        .elems()
        .find(|p| p.get("page").as_u64() == Some(req))
        .unwrap_or_else(|| pages.first());
    let [p_cid, p_dur, p_dim] = page.pick("cid duration dimension");
    let [w, h] = p_dim.or(dim).pick("width height");
    Ok(VideoMetadata {
        cid: p_cid.or(cid).as_u64().ok_or(Error::UpstreamChanged)?,
        bvid: bvid.as_str().map_or_else(String::new, Cow::into_owned),
        title: title.trimmed(),
        content,
        thumb_url: pic.media(base_url(), is_reviewed_media_host),
        author: owner.get("name").non_empty(),
        width: w.u32_or0(),
        height: h.u32_or0(),
        duration: p_dur.or(dur).as_f64().unwrap_or(0.0),
    })
}

pub fn build_video_post(
    meta: VideoMetadata,
    durl_p: Option<&[u8]>,
    dash_p: Option<&[u8]>,
    raw_url: &str,
) -> Result<Post> {
    let mut err = None;
    let durl = durl_p
        .and_then(|p| parse_durl(p).map_err(|e| err = Some(e)).ok())
        .flatten();
    let dash = dash_p
        .and_then(|p| {
            parse_dash(p)
                .map_err(|e| {
                    err.get_or_insert(e);
                })
                .ok()
        })
        .flatten();
    let (dh, dq) = durl
        .as_ref()
        .map_or((0, 0), |(_, q)| (quality_height(*q), *q));
    let (sh, sq) = dash.as_ref().map_or((0, 0), |(m, q)| (m.height, *q));
    let dur = (meta.duration > 0.0).then_some(meta.duration);
    let media = if let Some((mut m, _)) =
        dash.filter(|_| durl.is_none() || sh > dh || (sh == dh && sq as i64 > dq))
    {
        m.thumb_url = meta.thumb_url;
        m.duration = m.duration.filter(|&v| v > 0.0).or(dur);
        m
    } else if let Some((mut urls, _)) = durl {
        MediaItem::video(
            urls.remove(0),
            meta.thumb_url,
            meta.width,
            meta.height,
            dur,
            urls,
        )
    } else {
        return Err(err.unwrap_or(Error::MediaUnavailable));
    };
    let mut post = Post::build(
        PlatformId::Bilibili,
        meta.bvid,
        meta.content,
        raw_url.into(),
        meta.author,
        vec![media],
    );
    post.title = meta.title;
    Ok(post)
}

fn parse_durl(payload: &[u8]) -> Result<Option<(Vec<String>, i64)>> {
    let [durl, quality] = ok_root(payload)?.get("data").pick("durl quality");
    let [url, baks] = durl.first().pick("url backup_url");
    let mut urls = Vec::new();
    for r in url
        .as_str()
        .into_iter()
        .chain(baks.elems().filter_map(Json::as_str))
    {
        extend_mirrors(&mut urls, &r, base_url());
    }
    Ok((!urls.is_empty()).then(|| (urls, quality.as_i64().unwrap_or(0))))
}

fn parse_dash(payload: &[u8]) -> Result<Option<(MediaItem, u64)>> {
    let [vids, auds, dur] = ok_root(payload)?
        .get("data")
        .get("dash")
        .pick("video audio duration");
    let base = base_url();
    let best_v = vids
        .elems()
        .filter(|&s| !stream_urls(s, base, false).is_empty())
        .map(|v| {
            let [id, w, h, cid, bw] = v.pick("id width height codecid bandwidth");
            let (id, w, h) = (id.as_u64().unwrap_or(0), w.u32_or0(), h.u32_or0());
            let cp = match cid.as_u64().unwrap_or(0) {
                7 => 3u64,
                12 => 2,
                13 => 1,
                _ => 0,
            };
            ((id, h, w, cp, bw.as_u64().unwrap_or(0)), (v, id, w, h))
        })
        .max_by_key(|(k, _)| *k);
    let Some((_, (v, vid_id, vw, vh))) = best_v else {
        return Ok(None);
    };
    let mut vu = stream_urls(v, base, true);
    let mut item = MediaItem::video(vu.remove(0), None, vw, vh, dur.as_f64(), vu);
    if let Some(a) = auds
        .elems()
        .filter(|&s| !stream_urls(s, base, false).is_empty())
        .max_by_key(|a| {
            let [bw, id] = a.pick("bandwidth id");
            (bw.as_u64().unwrap_or(0), id.as_u64().unwrap_or(0))
        })
    {
        let mut au = stream_urls(a, base, true);
        item.audio_url = Some(au.remove(0));
        item.audio_backup_urls = au;
    }
    Ok(Some((item, vid_id)))
}

fn stream_urls(s: Json<'_>, base: &Url, expand: bool) -> Vec<String> {
    let [b1, b2, k1, k2] = s.pick("baseUrl base_url backupUrl backup_url");
    let mut urls = Vec::with_capacity(if expand { 6 } else { 1 });
    for r in [b1, b2].into_iter().filter_map(Json::as_str).chain(
        [k1, k2]
            .into_iter()
            .flat_map(Json::elems)
            .filter_map(Json::as_str),
    ) {
        if expand {
            extend_mirrors(&mut urls, &r, base);
        } else if let Some(u) = u::normalize_media_url(&r, base, is_reviewed_media_host) {
            urls.push(u);
            break;
        }
    }
    urls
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
    let [id_str, mods] = ok_root(payload)?
        .get("data")
        .get("item")
        .obj()
        .ok_or(Error::UpstreamChanged)?
        .pick("id_str modules");
    let aid = id_str.non_empty().unwrap_or_else(|| id.to_owned());
    let (mut title, mut author, mut parts, mut media, base) =
        (String::new(), None, Vec::new(), Vec::new(), base_url());
    let push_t = |ps: &mut Vec<String>, s: &str| {
        if !s.trim().is_empty() {
            ps.push(s.trim().to_owned());
        }
    };
    if mods.is_arr() {
        for m in mods.elems() {
            let [mt, mtitle, mauth, mcont] =
                m.pick("module_type module_title module_author module_content");
            match mt.as_str().as_deref().unwrap_or("") {
                "MODULE_TYPE_TITLE" => {
                    if let Some(t) = mtitle.str("text") {
                        title = t.trim().to_owned();
                    }
                }
                "MODULE_TYPE_AUTHOR" => author = mauth.get("name").non_empty(),
                "MODULE_TYPE_CONTENT" => {
                    for p in mcont.get("paragraphs").elems() {
                        let [pt, pp] = p.pick("text pic");
                        if pt.is_some() {
                            let mut w = String::new();
                            collect_words(pt, &mut w);
                            push_t(&mut parts, &w);
                        }
                        media.extend(
                            pp.get("pics")
                                .elems()
                                .filter_map(|x| parse_opus_pic(x, base)),
                        );
                    }
                }
                _ => {}
            }
        }
    } else if mods.is_obj() {
        let [mauth, mdyn] = mods.pick("module_author module_dynamic");
        author = mauth.get("name").non_empty();
        let [desc, maj] = mdyn.pick("desc major");
        if let Some(t) = desc.str("text") {
            push_t(&mut parts, &t);
        }
        match maj.str("type").as_deref().unwrap_or("") {
            "MAJOR_TYPE_OPUS" => {
                let [ot, os, op] = maj.get("opus").pick("title summary pics");
                if let Some(t) = ot.as_str() {
                    title = t.trim().to_owned();
                }
                if parts.is_empty()
                    && let Some(s) = os.str("text")
                {
                    push_t(&mut parts, &s);
                }
                media.extend(op.elems().filter_map(|x| parse_opus_pic(x, base)));
            }
            mt @ ("MAJOR_TYPE_ARCHIVE" | "MAJOR_TYPE_COMMON" | "MAJOR_TYPE_PGC") => {
                let key = match mt {
                    "MAJOR_TYPE_ARCHIVE" => "archive",
                    "MAJOR_TYPE_COMMON" => "common",
                    _ => "pgc",
                };
                let [ct, cd, cc] = maj.get(key).pick("title desc cover");
                if title.is_empty()
                    && let Some(t) = ct.as_str()
                {
                    title = t.trim().to_owned();
                }
                if parts.is_empty()
                    && let Some(d) = cd.as_str()
                {
                    push_t(&mut parts, &d);
                }
                if let Some(u) = cc.media(base, is_reviewed_media_host) {
                    media.push(MediaItem::image(u, None, 0, 0));
                }
            }
            _ => {}
        }
    } else {
        return Err(Error::UpstreamChanged);
    }
    dedupe_media(&mut media);
    let content = parts.join("\n").trim().to_owned();
    if title.is_empty() && content.is_empty() && media.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let raw = format!("{WEB}/opus/{aid}");
    let mut post = Post::build(PlatformId::Bilibili, aid, content, raw, author, media);
    post.title = title;
    Ok(post)
}

fn parse_opus_pic(pic: Json<'_>, base: &Url) -> Option<MediaItem> {
    let [u, w, h, live] = pic.pick("url width height live_url");
    let url = u.media(base, is_reviewed_media_host)?;
    let (w, h) = (w.u32_or0(), h.u32_or0());
    match live.media(base, is_reviewed_media_host) {
        Some(l) => Some(MediaItem::live_photo(url, l, None, w, h)),
        None => Some(MediaItem::image(url, None, w, h)),
    }
}

pub fn parse_audio(info_p: &[u8], url_p: &[u8], sid: &str) -> Result<Post> {
    let [title, intro, uname, cover, dur] = ok_root(info_p)?
        .get("data")
        .obj()
        .ok_or(Error::NotFound)?
        .pick("title intro uname cover duration");
    let mut urls = Vec::new();
    for raw in ok_root(url_p)?
        .get("data")
        .get("cdns")
        .elems()
        .filter_map(Json::as_str)
    {
        extend_mirrors(&mut urls, &raw, base_url());
    }
    if urls.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let item = MediaItem::audio(
        urls.remove(0),
        cover.media(base_url(), is_reviewed_media_host),
        dur.as_f64().filter(|&d| d > 0.0),
        urls,
    );
    let (raw, author) = (format!("{WEB}/audio/au{sid}"), uname.non_empty());
    let mut post = Post::build(
        PlatformId::Bilibili,
        sid.into(),
        intro.trimmed(),
        raw,
        author,
        vec![item],
    );
    post.kind = PostKind::Music;
    post.title = title.trimmed();
    Ok(post)
}

fn check_api_code(root: Json<'_>) -> Result<()> {
    let code = root.get("code").as_i64().unwrap_or(0);
    if code == 0 {
        return Ok(());
    }
    let msg = root.get("message").trimmed();
    let d = if msg.is_empty() {
        format!("code={code}")
    } else {
        msg
    };
    Err(match code {
        -404 | 62002 | 62004 => Error::NotFound,
        -352 | 412 => Error::RateLimited,
        4101152 => Error::ContentUnavailable("动态不可见".into()),
        4511001 => Error::ContentUnavailable("音乐未找到或已下架".into()),
        -403 | 62012 => Error::ContentUnavailable(d),
        _ if d.contains("不存在") || d.contains("不可见") || d.contains("已下架") => {
            Error::NotFound
        }
        _ if d.contains("风控") || d.contains("412") => Error::RateLimited,
        _ => Error::ContentUnavailable(format!("Bilibili 返回错误: {d}")),
    })
}

fn collect_words(v: Json<'_>, out: &mut String) {
    if v.is_obj() {
        for (k, c) in v.fields() {
            if k == "words" {
                if let Some(s) = c.as_str() {
                    out.push_str(&s);
                }
            } else {
                collect_words(c, out);
            }
        }
    } else if v.is_arr() {
        for c in v.elems() {
            collect_words(c, out);
        }
    }
}

fn extend_mirrors(urls: &mut Vec<String>, raw: &str, base: &Url) {
    let Some(orig) = u::normalize_media_url(raw, base, is_reviewed_media_host) else {
        return;
    };
    let Some(rest) = orig.strip_prefix("https://") else {
        return;
    };
    let end = rest
        .bytes()
        .position(|b| b"/?#".contains(&b))
        .unwrap_or(rest.len());
    let (host, tail) = (&rest[..end], &rest[end..]);
    let bili = host.eq_ignore_ascii_case("bilivideo.com") || host.ends_with(".bilivideo.com");
    let risk = host.eq_ignore_ascii_case("upos-sz-mirrorhw.bilivideo.com");
    let mut push = |u: String| {
        if !urls.contains(&u) {
            urls.push(u);
        }
    };
    if !bili || !risk {
        push(orig.clone());
    }
    if bili {
        for m in MIRRORS.split_ascii_whitespace() {
            push(format!("https://{m}{tail}"));
        }
        if risk {
            push(orig);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilibili_helpers_and_links() {
        for h in "upos-sz-estgoss.bilivideo.com i1.hdslb.com upos-hz-mirrorakam.akamaized.net"
            .split_whitespace()
        {
            assert!(is_reviewed_media_host(h));
        }
        for h in ["bilivideo.com.evil.test", "evil.example.com"] {
            assert!(!is_reviewed_media_host(h));
        }
        let mut out = String::new();
        collect_words(
            Json::parse_object(
                br#"{"nodes":[{"word":{"words":"hello "}},{"word":{"words":"world"}}]}"#,
            )
            .unwrap(),
            &mut out,
        );
        assert_eq!(out, "hello world");
        assert_eq!(av2bv(116203896969970), "BV1R6NFzXE1H");
        assert_eq!(bv2av("BV1R6NFzXE1H"), Some(116203896969970));
        assert_eq!(bv2av("not-a-bvid"), None);
        let cases = "\
https://www.bilibili.com/video/BV1R6NFzXE1H=>https://www.bilibili.com/video/BV1R6NFzXE1H
https://m.bilibili.com/video/BV1R6NFzXE1H?p=2&spm_id_from=333.999=>https://www.bilibili.com/video/BV1R6NFzXE1H?p=2
https://www.bilibili.com/video/BV1R6NFzXE1H?p=1=>https://www.bilibili.com/video/BV1R6NFzXE1H
https://www.bilibili.com/en/video/BV1R6NFzXE1H/=>https://www.bilibili.com/video/BV1R6NFzXE1H
https://www.bilibili.com/video/av116203896969970=>https://www.bilibili.com/video/BV1R6NFzXE1H
https://www.bilibili.com/opus/1283104301977174032=>https://www.bilibili.com/opus/1283104301977174032
https://t.bilibili.com/1283104301977174032=>https://www.bilibili.com/opus/1283104301977174032
https://www.bilibili.com/audio/au2854883=>https://www.bilibili.com/audio/au2854883
https://b23.tv/abc123?share_source=copy_web=>https://b23.tv/abc123
https://bili2233.cn/abc123=>https://bili2233.cn/abc123
【视频】 https://www.bilibili.com/video/BV1R6NFzXE1H?share_source=copy_web，好看=>https://www.bilibili.com/video/BV1R6NFzXE1H
 BV1R6NFzXE1H =>https://www.bilibili.com/video/BV1R6NFzXE1H";
        for l in cases.lines() {
            let (a, b) = l.split_once("=>").unwrap();
            assert_eq!(extract(a).unwrap().as_str(), b, "{a}");
        }
        for bad in "https://evil-bilibili.com/video/BV1R6NFzXE1H https://www.bilibili.com.evil.test/video/BV1R6NFzXE1H https://www.bilibili.com/bangumi/play/ep123456 https://mall.bilibili.com/detail.html https://space.bilibili.com/123456 https://www.bilibili.com/audio/am10624 https://www.bilibili.com/audio/home https://www.bilibili.com/video/notabvid https://b23.tv/".split_whitespace() {
            assert!(extract(bad).is_err(), "{bad}");
        }
    }
}
