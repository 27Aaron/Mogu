use std::borrow::Cow;
use std::sync::Arc;

use reqwest::header::{LOCATION, SET_COOKIE};
use reqwest::{Client, RequestBuilder};
use tokio::sync::RwLock;
use url::Url;

use crate::cookie::normalized_opt;
use crate::error::{Error, Result};
use crate::http::{
    HTML_ACCEPT, MAX_API_BYTES, api_client, map_network_error, map_status, read_limited,
    with_headers,
};
use crate::json::{Json, pick};
use crate::model::{MediaItem, PlatformId, Post, dedupe_media};
use crate::platforms::{ParseRequest, impl_platform};
use crate::url as u;

const FP: &str = r#"{"os":"1","browser":"Chrome140,0,0,0","fonts":"undefined","screenInfo":"1920*1080*24","plugins":""}"#;
const VISITOR_URL: &str = "https://passport.weibo.com/visitor/visitor";
const JSON_ACCEPT: &str = "application/json, text/plain, */*";

pub mod link {
    pub use super::{WeiboRef, extract, normalize};
}
pub mod api {
    pub use super::{WeiboAuth, expand_short};
}
pub mod parse {
    pub use super::{is_reviewed_media_host, parse_status, parse_tv};
}

#[derive(Debug, Default)]
pub struct WeiboPlatform {
    visitor: Arc<RwLock<Option<String>>>,
}
impl_platform!(
    WeiboPlatform,
    PlatformId::Weibo,
    &["视频", "图文"],
    "https://weibo.com",
    resolve_wb
);

async fn resolve_wb(this: &WeiboPlatform, url: Url, req: &ParseRequest) -> Result<Post> {
    let c = api_client(req.proxy.clone())?;
    let t = match normalize(&url)? {
        WeiboRef::Short { url } => expand_short(&c, url).await?,
        t => t,
    };
    let auth = WeiboAuth::with_cache(req.cookie.clone(), Arc::clone(&this.visitor));
    match t {
        WeiboRef::Status { id, url } => parse_status(&auth.fetch_status(&c, &id).await?, &url, &id),
        WeiboRef::Tv { oid, url } => parse_tv(&auth.fetch_tv(&c, &oid).await?, &url, &oid),
        WeiboRef::Short { .. } => Err(Error::UpstreamChanged),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeiboRef {
    Status { id: String, url: Url },
    Tv { oid: String, url: Url },
    Short { url: Url },
}
impl WeiboRef {
    pub fn into_url(self) -> Url {
        match self {
            Self::Status { url, .. } | Self::Tv { url, .. } | Self::Short { url } => url,
        }
    }
}

pub fn extract(input: &str) -> Result<Url> {
    u::extract_with(input, normalize, WeiboRef::into_url)
}

fn parse_parts<'a>(host: &str, path: &'a str, query: &'a str) -> Option<(u8, &'a str)> {
    if host.eq_ignore_ascii_case("video.weibo.com") {
        return (path == "/show")
            .then(|| u::query_param(query, "fid").filter(|v| valid_oid(v)))
            .flatten()
            .map(|v| (b't', v));
    }
    if host.eq_ignore_ascii_case("mapp.api.weibo.cn") {
        return path
            .strip_prefix("/fx/")
            .filter(|r| !r.is_empty())
            .map(|r| (b'x', r));
    }
    let mut s = path.split('/').filter(|p| !p.is_empty());
    let (a, b, c, d) = (s.next(), s.next(), s.next(), s.next());
    if d.is_some() {
        return None;
    }
    if host.eq_ignore_ascii_case("m.weibo.cn") {
        return matches!((a, b, c), (Some("status" | "detail" | "statuses"), Some(id), None) if valid_id(id)).then(|| (b's', b.unwrap()));
    }
    if !u::host_matches(host, "weibo.com www.weibo.com weibo.cn www.weibo.cn", "") {
        return None;
    }
    match (a, b, c) {
        (Some("detail" | "status"), Some(id), None) if valid_id(id) => Some((b's', id)),
        (Some("tv"), Some("show"), Some(oid)) if valid_oid(oid) => Some((b't', oid)),
        (Some(u), Some(id), None)
            if !u.is_empty() && u.bytes().all(|x| x.is_ascii_digit()) && valid_id(id) =>
        {
            Some((b's', id))
        }
        _ => None,
    }
}

pub(crate) fn valid_parts(h: &str, p: &str, q: &str) -> bool {
    parse_parts(h, p, q).is_some()
}

pub fn normalize(url: &Url) -> Result<WeiboRef> {
    let bad = || Error::UnsupportedUrl(url.to_string());
    let host = u::validate_http_url(url)?;
    let pu = |s: String| Url::parse(&s).map_err(|_| bad());
    match parse_parts(host, url.path(), url.query().unwrap_or("")).ok_or_else(bad)? {
        (b's', id) => Ok(WeiboRef::Status {
            id: id.into(),
            url: pu(format!("https://weibo.com/detail/{id}"))?,
        }),
        (b't', oid) => Ok(WeiboRef::Tv {
            oid: oid.into(),
            url: pu(format!("https://weibo.com/tv/show/{oid}"))?,
        }),
        (_, r) => Ok(WeiboRef::Short {
            url: pu(format!("https://mapp.api.weibo.cn/fx/{r}"))?,
        }),
    }
}

fn valid_id(id: &str) -> bool {
    (6..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}
fn valid_oid(o: &str) -> bool {
    (3..=64).contains(&o.len())
        && o.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":_-".contains(&b))
}

pub struct WeiboAuth {
    user_cookie: Option<String>,
    visitor: Arc<RwLock<Option<String>>>,
}
impl WeiboAuth {
    pub fn new(user_cookie: Option<String>) -> Self {
        Self::with_cache(user_cookie, Arc::new(RwLock::new(None)))
    }
    fn with_cache(user_cookie: Option<String>, visitor: Arc<RwLock<Option<String>>>) -> Self {
        Self {
            user_cookie: normalized_opt(user_cookie.as_deref()),
            visitor,
        }
    }
    pub async fn fetch_status(&self, c: &Client, id: &str) -> Result<Vec<u8>> {
        let u = format!("https://weibo.com/ajax/statuses/show?id={id}&isGetLongText=true");
        let h = [("accept", JSON_ACCEPT), ("referer", "https://weibo.com/")];
        self.send(c, |ck| with_headers(c.get(&u), &h, Some(ck)))
            .await
    }
    pub async fn fetch_tv(&self, c: &Client, oid: &str) -> Result<Vec<u8>> {
        let enc: String =
            url::form_urlencoded::byte_serialize(format!("/tv/show/{oid}").as_bytes()).collect();
        let u = format!("https://weibo.com/tv/api/component?page={enc}");
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair(
                "data",
                &format!(r#"{{"Component_Play_Playinfo":{{"oid":"{oid}"}}}}"#),
            )
            .finish();
        let h = [
            ("accept", JSON_ACCEPT),
            ("content-type", "application/x-www-form-urlencoded"),
            ("referer", "https://weibo.com/tv/home"),
        ];
        self.send(c, |ck| {
            with_headers(c.post(&u), &h, Some(ck)).body(body.clone())
        })
        .await
    }
    async fn send(&self, c: &Client, build: impl Fn(&str) -> RequestBuilder) -> Result<Vec<u8>> {
        let mut refreshed = false;
        let mut ck = match &self.user_cookie {
            Some(v) => v.clone(),
            None => self.visitor(c, false).await?,
        };
        loop {
            let resp = build(&ck).send().await.map_err(map_network_error)?;
            let err = if resp.status().is_redirection() {
                let loc = resp
                    .headers()
                    .get(LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if !loc.contains("passport.weibo.com") {
                    return Err(Error::UpstreamChanged);
                }
                Error::LoginRequired
            } else {
                map_status(resp.status(), false)?;
                let bytes = read_limited(resp, MAX_API_BYTES).await?;
                match Json::parse_object(&bytes) {
                    Some(j) if j.get("ok").as_i64() == Some(-100) => Error::LoginRequired,
                    None if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<') => {
                        Error::UpstreamChanged
                    }
                    _ => return Ok(bytes),
                }
            };
            if refreshed {
                return Err(err);
            }
            (ck, refreshed) = (self.visitor(c, true).await?, true);
        }
    }
    async fn visitor(&self, c: &Client, force: bool) -> Result<String> {
        if !force && let Some(v) = self.visitor.read().await.clone() {
            return Ok(v);
        }
        let val = fetch_visitor_cookie(c).await?;
        *self.visitor.write().await = Some(val.clone());
        Ok(val)
    }
}

pub async fn expand_short(c: &Client, mut cur: Url) -> Result<WeiboRef> {
    for _ in 0..=5 {
        let resp = c
            .get(cur.clone())
            .header("accept", HTML_ACCEPT)
            .send()
            .await
            .map_err(map_network_error)?;
        if resp.status().is_redirection() {
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(Error::UpstreamChanged)?;
            match normalize(&cur.join(loc).map_err(|_| Error::UpstreamChanged)?) {
                Ok(WeiboRef::Short { url }) => cur = url,
                Ok(t) => return Ok(t),
                Err(Error::UnsupportedUrl(_)) => return Err(Error::UpstreamChanged),
                Err(e) => return Err(e),
            }
            continue;
        }
        map_status(resp.status(), false)?;
        return match normalize(&cur)? {
            WeiboRef::Short { .. } => Err(Error::UpstreamChanged),
            t => Ok(t),
        };
    }
    Err(Error::UpstreamChanged)
}

async fn visitor_send(req: RequestBuilder, err_lbl: &str) -> Result<reqwest::Response> {
    let r = req
        .send()
        .await
        .map_err(|e| Error::Network(format!("{err_lbl}: {}", e.without_url())))?;
    match r.status().as_u16() {
        200..=299 => Ok(r),
        403 | 418 | 429 => Err(Error::RateLimited),
        n => Err(Error::Network(format!("访客服务返回 HTTP {n}"))),
    }
}

async fn fetch_visitor_cookie(c: &Client) -> Result<String> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("cb", "gen_callback")
        .append_pair("fp", FP)
        .finish();
    let h1 = [
        ("accept", "*/*"),
        ("content-type", "application/x-www-form-urlencoded"),
        ("referer", VISITOR_URL),
    ];
    let r1 = visitor_send(
        with_headers(
            c.post("https://passport.weibo.com/visitor/genvisitor"),
            &h1,
            None,
        )
        .body(body),
        "获取微博访客标识失败",
    )
    .await?;
    let tid = jsonp_obj(&read_limited(r1, 65536).await?)?
        .get("data")
        .get("tid")
        .non_empty()
        .ok_or(Error::UpstreamChanged)?;
    let enc_t: String = url::form_urlencoded::byte_serialize(tid.as_bytes()).collect();
    let u2 = format!(
        "{VISITOR_URL}?a=incarnate&t={enc_t}&w=2&c=095&gc=&cb=cross_domain&from=weibo&_rand=0.123"
    );
    let r2 = visitor_send(
        with_headers(
            c.get(&u2),
            &[("accept", "*/*"), ("referer", VISITOR_URL)],
            None,
        ),
        "获取微博访客 Cookie 失败",
    )
    .await?;
    let (mut sub, mut subp) = (None, None);
    for h in r2.headers().get_all(SET_COOKIE) {
        if let Ok(s) = h.to_str()
            && let Some((k, v)) = s.split(';').next().and_then(|p| p.split_once('='))
        {
            match k.trim() {
                "SUB" => sub = Some(v.trim().to_owned()),
                "SUBP" => subp = Some(v.trim().to_owned()),
                _ => {}
            }
        }
    }
    let bytes = read_limited(r2, 65536).await?;
    let [ds, dp] = pick!(jsonp_obj(&bytes)?.get("data"), "sub subp");
    match (
        sub.filter(|s| !s.is_empty()).or_else(|| ds.non_empty()),
        subp.filter(|s| !s.is_empty()).or_else(|| dp.non_empty()),
    ) {
        (Some(a), Some(b)) => Ok(format!("SUB={a}; SUBP={b}")),
        _ => Err(Error::UpstreamChanged),
    }
}

fn jsonp_obj(raw: &[u8]) -> Result<Json<'_>> {
    let s = raw
        .iter()
        .position(|&b| b == b'(')
        .ok_or(Error::UpstreamChanged)?;
    let e = raw
        .iter()
        .rposition(|&b| b == b')')
        .ok_or(Error::UpstreamChanged)?;
    (e > s)
        .then(|| Json::parse_object(&raw[s + 1..e]))
        .flatten()
        .ok_or(Error::UpstreamChanged)
}

pub fn is_reviewed_media_host(h: &str) -> bool {
    u::host_matches(
        h,
        "video.weibo.com video.weibo.cn",
        "sinaimg.cn weibocdn.com",
    )
}
fn norm_m(r: &str, base: &Url) -> Option<String> {
    u::normalize_media_url(r, base, is_reviewed_media_host)
}
fn murl(j: Json<'_>, base: &Url) -> Option<String> {
    j.media(base, is_reviewed_media_host)
}

pub fn parse_status(payload: &[u8], raw_url: &Url, id: &str) -> Result<Post> {
    let st = Json::parse_object(payload).ok_or(Error::UpstreamChanged)?;
    let [ok, ec, msg, traw, text, user, mix, pids, pics, page, rt] = pick!(
        st,
        "ok error_code message text_raw text user mix_media_info pic_ids pic_infos page_info retweeted_status"
    );
    let (ok_n, err_n) = (ok.as_i64(), ec.as_i64());
    if ok_n == Some(-100) {
        return Err(Error::LoginRequired);
    }
    let nf = msg
        .as_str()
        .as_deref()
        .is_some_and(|m| m.contains("不存在") || m.contains("已删除") || m.contains("不可见"));
    if ok_n == Some(0) || err_n == Some(20101) || nf {
        return Err(Error::NotFound);
    }
    let [p_short, p_ot, p_pic, p_info] = if page.is_obj() {
        pick!(page, "short_url object_type page_pic media_info")
    } else {
        [Json::NONE; 4]
    };
    if ok_n.is_none()
        && err_n.is_none()
        && !traw.is_some()
        && !text.is_some()
        && !rt.is_obj()
        && !mix.get("items").first().is_some()
        && pics.fields_raw().next().is_none()
        && p_ot.as_str().as_deref() != Some("video")
    {
        return Err(Error::UpstreamChanged);
    }
    let mut content = clean_text(traw.as_str().as_deref(), text.as_str().as_deref(), p_short);
    let mut media = Vec::new();
    collect_media(
        [mix, pids, pics, rt],
        [p_ot, p_pic, p_info],
        raw_url,
        0,
        &mut media,
    )?;
    dedupe_media(&mut media);
    if content.is_empty() && rt.is_obj() {
        let [rtr, rtx, rpg] = pick!(rt, "text_raw text page_info");
        content = clean_text(
            rtr.as_str().as_deref(),
            rtx.as_str().as_deref(),
            rpg.get("short_url"),
        );
    }
    if media.is_empty() && content.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    Ok(Post::build(
        PlatformId::Weibo,
        id.into(),
        content,
        raw_url.to_string(),
        user.get("screen_name").non_empty(),
        media,
    ))
}

pub fn parse_tv(payload: &[u8], raw_url: &Url, oid: &str) -> Result<Post> {
    let [code, data] = pick!(
        Json::parse_object(payload).ok_or(Error::UpstreamChanged)?,
        "code data"
    );
    if !code.is_some() {
        return Err(Error::UpstreamChanged);
    }
    if !(code.as_i64() == Some(100_000) || code.as_str().as_deref() == Some("100000")) {
        return Err(Error::NotFound);
    }
    let play = data
        .obj()
        .ok_or(Error::UpstreamChanged)?
        .get("Component_Play_Playinfo")
        .obj()
        .ok_or(Error::NotFound)?;
    let [raw_urls, cover, text, dur, nick, author] =
        pick!(play, "urls cover_image text duration_time nickname author");
    let mut urls: Vec<(u32, String)> = Vec::new();
    for (lbl, val) in raw_urls.fields() {
        if let Some(raw) = val.as_str()
            && let Some(u) = norm_m(&raw, raw_url)
            && !urls.iter().any(|(_, e)| *e == u)
        {
            urls.push((quality_score(&lbl, &raw), u));
        }
    }
    let (primary, baks) = u::rank_urls(urls).ok_or(Error::MediaUnavailable)?;
    let content = text
        .as_str()
        .map(|t| u::strip_html_fragment(&t).trim().to_owned())
        .unwrap_or_default();
    let item = MediaItem::video(primary, murl(cover, raw_url), 0, 0, dur.as_f64(), baks);
    Ok(Post::build(
        PlatformId::Weibo,
        oid.into(),
        content,
        raw_url.to_string(),
        nick.or(author).non_empty(),
        vec![item],
    ))
}

fn clean_text(raw: Option<&str>, html: Option<&str>, short: Json<'_>) -> String {
    let base: Cow<'_, str> = raw
        .map(Cow::Borrowed)
        .or_else(|| html.map(|h| Cow::Owned(u::strip_html_fragment(h))))
        .unwrap_or_default();
    let norm = u::normalize_newlines(&base);
    if let Some(s) = short.as_str().filter(|s| !s.is_empty())
        && norm.contains(s.as_ref())
    {
        return norm.replace(s.as_ref(), "").trim().to_owned();
    }
    norm.trim().to_owned()
}

fn collect_media(
    [mix, pids, pinfos, rt]: [Json<'_>; 4],
    [p_ot, p_pic, p_info]: [Json<'_>; 3],
    base: &Url,
    depth: usize,
    out: &mut Vec<MediaItem>,
) -> Result<()> {
    if depth > 3 {
        return Err(Error::UpstreamChanged);
    }
    let items = mix.get("items");
    if items.first().is_some() {
        for item in items.elems() {
            let [ik, data] = pick!(item, "type data");
            let d = data.obj().ok_or(Error::UpstreamChanged)?;
            let [dk, ot] = pick!(d, "type object_type");
            let kind = ik.or(dk).or(ot).as_str().unwrap_or(Cow::Borrowed("pic"));
            if kind.eq_ignore_ascii_case("video") {
                let [pp, mi] = pick!(d, "page_pic media_info");
                if let Some(m) = page_video_media(pp, mi, base) {
                    out.push(m);
                }
            } else {
                push_pic_media(&kind, d, base, out, false)?;
            }
        }
        return Ok(());
    }
    let mut entries: Vec<_> = pinfos.fields_raw().collect();
    if !entries.is_empty() {
        let mut emit = |info: Json<'_>| {
            push_pic_media(
                info.str("type").as_deref().unwrap_or("pic"),
                info,
                base,
                out,
                true,
            )
        };
        for id in pids.elems().filter_map(Json::as_str) {
            if let Some((_, slot)) = entries
                .iter_mut()
                .find(|(k, v)| v.is_some() && k.as_ref() == id.as_bytes())
            {
                emit(std::mem::replace(slot, Json::NONE))?;
            }
        }
        for (_, info) in entries {
            if info.is_some() {
                emit(info)?;
            }
        }
        return Ok(());
    }
    if p_ot.as_str().as_deref() == Some("video") {
        if let Some(m) = page_video_media(p_pic, p_info, base) {
            out.push(m);
        }
    } else if rt.is_obj() {
        let [m, pi, p, pg, r] = pick!(
            rt,
            "mix_media_info pic_ids pic_infos page_info retweeted_status"
        );
        let [ot, pp, mi] = pick!(pg, "object_type page_pic media_info");
        collect_media([m, pi, p, r], [ot, pp, mi], base, depth + 1, out)?;
    }
    Ok(())
}

fn push_pic_media(
    kind: &str,
    obj: Json<'_>,
    base: &Url,
    out: &mut Vec<MediaItem>,
    strict: bool,
) -> Result<()> {
    let [lg, th, vid] = pick!(obj, "largest thumbnail video");
    let [lg_url, w, h] = pick!(lg, "url width height");
    let th_url = th.get("url");
    let (lg_u, th_u, w, h) = (
        murl(lg_url, base),
        murl(th_url, base),
        w.u32_or0(),
        h.u32_or0(),
    );
    let (live, gif, is_v) = (
        kind.eq_ignore_ascii_case("livephoto"),
        kind.eq_ignore_ascii_case("gif"),
        kind.eq_ignore_ascii_case("video"),
    );
    if (live || gif || (strict && is_v))
        && let Some(rv) = vid.as_str().filter(|s| !s.trim().is_empty())
    {
        if let Some(vu) = norm_m(&rv, base) {
            let cov = th_u.clone().or_else(|| lg_u.clone());
            out.push(if live && let Some(img) = lg_u.or(th_u) {
                MediaItem::live_photo(img, vu, cov, w, h)
            } else if gif {
                MediaItem::gif(vu, cov, w, h)
            } else {
                MediaItem::video(vu, cov, w, h, None, vec![])
            });
            return Ok(());
        } else if strict {
            return Ok(());
        }
    }
    if let Some(img) = lg_u.clone().or_else(|| th_u.clone()) {
        out.push(MediaItem::image(
            img,
            if strict { th_u.or(lg_u) } else { th_u },
            w,
            h,
        ));
        return Ok(());
    }
    let has = |u: Json<'_>| u.as_str().is_some_and(|s| !s.trim().is_empty());
    if !strict || has(lg_url) || has(th_url) {
        Ok(())
    } else {
        Err(Error::UpstreamChanged)
    }
}

fn page_video_media(page_pic: Json<'_>, info: Json<'_>, base: &Url) -> Option<MediaItem> {
    let [list, hd, sd, def_dur] = pick!(info, "playback_list mp4_hd_url mp4_sd_url duration");
    let def_dur = def_dur.as_f64();
    let mut cands: Vec<(String, u32, u32, Option<f64>, u64)> = Vec::new();
    for pb in list.elems() {
        let [url, w, h, dur, br] = pick!(pb.get("play_info"), "url width height duration bitrate");
        let Some(u) = murl(url, base) else { continue };
        let br = br.as_u64();
        if br.is_none() && find_ci(u.split('?').next().unwrap_or(&u), ".mp4").is_none() {
            continue;
        }
        if !cands.iter().any(|(e, ..)| *e == u) {
            cands.push((u, w.u32_or0(), h.u32_or0(), dur.as_f64(), br.unwrap_or(0)));
        }
    }
    for u in [hd, sd].into_iter().filter_map(|x| murl(x, base)) {
        if !cands.iter().any(|(e, ..)| *e == u) {
            cands.push((u, 0, 0, def_dur, 0));
        }
    }
    cands.sort_by_key(|(_, w, h, _, br)| std::cmp::Reverse((*br, w.saturating_mul(*h))));
    if cands.is_empty() {
        return None;
    }
    let (primary, w, h, dur, _) = cands.remove(0);
    let thumb = page_pic
        .as_scalar_str()
        .or_else(|| page_pic.str("url"))
        .and_then(|r| norm_m(&r, base));
    Some(MediaItem::video(
        primary,
        thumb,
        w,
        h,
        dur.or(def_dur),
        cands.into_iter().map(|(u, ..)| u).collect(),
    ))
}

fn quality_score(label: &str, url: &str) -> u32 {
    let fnum = |s: &str| -> Option<u32> {
        let i = s.bytes().position(|b| b.is_ascii_digit())?;
        let n = s.as_bytes()[i..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        s[i..i + n].parse().ok()
    };
    let tag = |s: &str, tbl: &[(&str, u32)]| {
        tbl.iter()
            .find(|(p, _)| find_ci(s, p).is_some())
            .map(|(_, sc)| *sc)
    };
    if let Some(s) = fnum(label) {
        return s;
    }
    if let Some(pos) = find_ci(url, "label=") {
        let v = &url[pos + 6..];
        let t = [
            ("uhd", 2160),
            ("4k", 2160),
            ("1080", 1080),
            ("720", 720),
            ("hd", 480),
        ];
        if let Some(s) = fnum(v).or_else(|| tag(v, &t)) {
            return s;
        }
    }
    tag(
        url,
        &[
            ("2160", 2160),
            ("4k", 2160),
            ("1080", 1080),
            ("720", 720),
            ("480", 480),
        ],
    )
    .unwrap_or(0)
}

fn find_ci(h: &str, n: &str) -> Option<usize> {
    h.as_bytes()
        .windows(n.len())
        .position(|w| w.eq_ignore_ascii_case(n.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weibo_helpers_and_links() {
        assert_eq!(
            u::strip_html_fragment("<a href=\"//s.weibo.com\">#话题#</a> A &amp; B"),
            "#话题# A & B"
        );
        let j = jsonp_obj(br#"cb({"retcode":20000000,"data":{"tid":"abc"}});"#).unwrap();
        assert_eq!(j.get("data").str("tid").as_deref(), Some("abc"));
        let base = Url::parse("https://weibo.com/detail/RxXcJu4Fb").unwrap();
        assert_eq!(
            norm_m("//wx1.sinaimg.cn/large/a.jpg#frag", &base).as_deref(),
            Some("https://wx1.sinaimg.cn/large/a.jpg")
        );
        assert_eq!(
            norm_m("http://f.video.weibocdn.com/v.mp4", &base).as_deref(),
            Some("https://f.video.weibocdn.com/v.mp4")
        );
        assert!(
            norm_m("https://evil.example.com/a.jpg", &base).is_none()
                && norm_m("javascript:alert(1)", &base).is_none()
        );
        let ok = "\
看看这个 https://weibo.com/2247657845/RxXcJu4Fb 。=>https://weibo.com/detail/RxXcJu4Fb
https://m.weibo.cn/status/5380924097167769=>https://weibo.com/detail/5380924097167769
https://weibo.com/tv/show/1034:5380919452958736=>https://weibo.com/tv/show/1034:5380919452958736
https://video.weibo.com/show?fid=1034:5380919452958736&foo=bar=>https://weibo.com/tv/show/1034:5380919452958736
https://weibo.com/2247657845/RxXcJu4Fb?from=page_100505&wvr=6&mod=weibotime=>https://weibo.com/detail/RxXcJu4Fb
https://m.weibo.cn/status/RxXcJu4Fb?jumpfrom=weibocom&from=10C4193010=>https://weibo.com/detail/RxXcJu4Fb
https://mapp.api.weibo.cn/fx/abc123?from=1=>https://mapp.api.weibo.cn/fx/abc123
http://weibo.com/detail/RxXcJu4Fb=>https://weibo.com/detail/RxXcJu4Fb";
        let bad = "https://evilweibo.com/detail/5380924097167769 https://weibo.com.evil.test/detail/5380924097167769 https://weibo.com/u/1234567890 https://weibo.com/ttarticle/p/show?id=2309405312350592041114 https://example.com/detail/5380924097167769";
        let gh = "wx1.sinaimg.cn f.video.weibocdn.com g.us.sinaimg.cn video.weibo.com";
        u::check_links(
            extract,
            is_reviewed_media_host,
            gh,
            "evil.example.com sinaimg.cn.evil.test",
            ok,
            bad,
        );
    }
}
