use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::Client;
use url::Url;

use crate::cookie::normalized_opt;
use crate::error::{Error, Result};
use crate::http::{api_client, send_limited, with_headers};
use crate::json::{Json, pick};
use crate::model::{MediaItem, PlatformId, Post};
use crate::platforms::{ParseRequest, impl_platform};
use crate::url as u;

const HOSTS: &str = "weixin.qq.com www.weixin.qq.com channels.weixin.qq.com";
const SHARE_BASE: &str = "https://weixin.qq.com/sph/";
const YUANBAO_API: &str = "https://yuanbao.tencent.com/api/weixin/get_parse_result";
const YUANBAO_ORIGIN: &str = "https://yuanbao.tencent.com";
const YUANBAO_REFERER: &str = "https://yuanbao.tencent.com/";
const FEED_API: &str = "https://channels.weixin.qq.com/finder-preview/api/feed/get_feed_info";
const FEED_PAGE: &str = "https://channels.weixin.qq.com/finder-preview/pages/feed";
const FEED_ORIGIN: &str = "https://channels.weixin.qq.com";

pub mod link {
    pub use super::{WechatChannelsRef, extract, is_allowed_page_host, normalize};
}
pub mod api {
    pub use super::{fetch_feed_info, fetch_parse_result};
}
pub mod parse {
    pub use super::{
        PlayableInfo, is_reviewed_media_host, parse_feed_info, parse_playable_url,
        parse_yuanbao_result,
    };
}

#[derive(Debug, Default)]
pub struct WechatChannelsPlatform;
impl_platform!(
    WechatChannelsPlatform,
    PlatformId::WechatChannels,
    &["视频"],
    "https://channels.weixin.qq.com",
    resolve_wc
);

async fn resolve_wc(_: &WechatChannelsPlatform, url: Url, req: &ParseRequest) -> Result<Post> {
    let r = normalize(&url)?;
    let ck = normalized_opt(req.cookie.as_deref()).ok_or_else(|| {
        Error::Config(
            "微信视频号解析需要腾讯元宝 Cookie，请先运行 prism set cookie wechat_channels 配置"
                .into(),
        )
    })?;
    let c = api_client(req.proxy.clone())?;
    let raw = fetch_parse_result(&c, &r.id, &ck).await?;
    let info = parse_yuanbao_result(&raw)?;
    let (token, export_id) = parse_playable_url(&info.playable_url)?;
    let payload = fetch_feed_info(&c, &token, &export_id, &info.playable_url).await?;
    parse_feed_info(&payload, &r.url, &r.id, &info)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WechatChannelsRef {
    pub id: String,
    pub url: Url,
}
impl WechatChannelsRef {
    pub fn into_url(self) -> Url {
        self.url
    }
}

pub fn is_allowed_page_host(h: &str) -> bool {
    u::host_matches(h, HOSTS, "")
}

fn parse_parts<'a>(host: &str, path: &'a str, query: &'a str) -> Option<&'a str> {
    if !is_allowed_page_host(host) {
        return None;
    }
    let id = if host.eq_ignore_ascii_case("channels.weixin.qq.com") {
        let mut seg = path.split('/').filter(|s| !s.is_empty());
        match (seg.next(), seg.next(), seg.next(), seg.next()) {
            (Some("finder-preview"), Some("pages"), Some("sph"), None) => {
                u::query_param(query, "id")?
            }
            _ => return None,
        }
    } else {
        let mut seg = path.split('/').filter(|s| !s.is_empty());
        match (seg.next(), seg.next(), seg.next()) {
            (Some("sph"), Some(id), None) => id,
            _ => return None,
        }
    };
    u::valid_short_code(id).then_some(id)
}

#[inline]
pub(crate) fn valid_parts(h: &str, p: &str, q: &str) -> bool {
    parse_parts(h, p, q).is_some()
}

pub fn normalize(url: &Url) -> Result<WechatChannelsRef> {
    let bad = || Error::UnsupportedUrl(url.to_string());
    let host = u::validate_http_url(url)?;
    let id = parse_parts(host, url.path(), url.query().unwrap_or("")).ok_or_else(bad)?;
    let url = Url::parse(&format!("{SHARE_BASE}{id}")).map_err(|_| bad())?;
    Ok(WechatChannelsRef { id: id.into(), url })
}

pub fn extract(input: &str) -> Result<Url> {
    u::extract_with(input, normalize, WechatChannelsRef::into_url)
}

pub async fn fetch_parse_result(c: &Client, id: &str, ck: &str) -> Result<Vec<u8>> {
    let share = format!("{SHARE_BASE}{id}");
    let body = format!(
        r#"{{"type":"video_channel_url","url":{},"scene":1}}"#,
        serde_json::to_string(&share).map_err(|_| Error::UpstreamChanged)?
    );
    let h = [
        ("accept", "*/*"),
        ("accept-language", "zh-CN,zh;q=0.9"),
        ("content-type", "application/json"),
        ("origin", YUANBAO_ORIGIN),
        ("referer", YUANBAO_REFERER),
    ];
    send_limited(
        with_headers(c.post(YUANBAO_API), &h, Some(ck)).body(body),
        true,
    )
    .await
}

pub async fn fetch_feed_info(
    c: &Client,
    token: &str,
    export_id: &str,
    referer: &str,
) -> Result<Vec<u8>> {
    let rid = request_id();
    let url = Url::parse_with_params(FEED_API, [("_rid", rid.as_str()), ("_pageUrl", FEED_PAGE)])
        .map_err(|_| Error::UpstreamChanged)?;
    let body = format!(
        r#"{{"baseReq":{{"generalToken":{}}},"exportId":{}}}"#,
        serde_json::to_string(token).map_err(|_| Error::UpstreamChanged)?,
        serde_json::to_string(export_id).map_err(|_| Error::UpstreamChanged)?
    );
    let h = [
        ("accept", "application/json, text/plain, */*"),
        ("content-type", "application/json"),
        ("origin", FEED_ORIGIN),
        ("referer", referer),
    ];
    send_limited(with_headers(c.post(url), &h, None).body(body), false).await
}

fn request_id() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut h = RandomState::new().build_hasher();
    h.write_u64(now);
    h.write_u32(std::process::id());
    format!("{now:x}-{:08x}", h.finish() as u32)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayableInfo {
    pub playable_url: String,
    pub desc: String,
    pub author: Option<String>,
    pub cover_url: Option<String>,
}

pub fn parse_yuanbao_result(payload: &[u8]) -> Result<PlayableInfo> {
    let root = Json::parse_object(payload).ok_or(Error::UpstreamChanged)?;
    let [error, code, message, data] = pick!(root, "error code message data");
    if error.is_obj() {
        let [ecode, emsg] = pick!(error, "code message");
        if ecode.is_some() || emsg.is_some() {
            if ecode.as_scalar_str().as_deref() == Some("20000") {
                return Err(Error::LoginRequired);
            }
            let m = emsg
                .non_empty()
                .unwrap_or_else(|| "腾讯元宝解析失败".into());
            return Err(Error::ContentUnavailable(m));
        }
    }
    if let Some(c) = code.as_scalar_str()
        && c.trim() != "0"
    {
        let m = message
            .non_empty()
            .unwrap_or_else(|| "腾讯元宝解析失败".into());
        return Err(Error::ContentUnavailable(m));
    }
    let data = data.obj().unwrap_or(Json::NONE);
    let [playable, export, desc, author, cover] =
        pick!(data, "playable_url wx_export_id desc author cover_url");
    let playable_url = playable
        .non_empty()
        .filter(|_| export.non_empty().is_some())
        .ok_or_else(|| Error::ContentUnavailable("视频不存在或已删除".into()))?;
    Ok(PlayableInfo {
        playable_url,
        desc: desc.as_str().unwrap_or_default().trim().to_owned(),
        author: author.non_empty(),
        cover_url: cover.non_empty(),
    })
}

pub fn parse_playable_url(playable_url: &str) -> Result<(String, String)> {
    let url = Url::parse(playable_url).map_err(|_| Error::UpstreamChanged)?;
    let (mut token, mut export_id) = (None, None);
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "token" if token.is_none() && !v.is_empty() => token = Some(v.into_owned()),
            "eid" if export_id.is_none() && !v.is_empty() => export_id = Some(v.into_owned()),
            _ => {}
        }
    }
    match (token, export_id) {
        (Some(t), Some(e)) => Ok((t, e)),
        _ => Err(Error::UpstreamChanged),
    }
}

pub fn parse_feed_info(
    payload: &[u8],
    raw_url: &Url,
    id: &str,
    meta: &PlayableInfo,
) -> Result<Post> {
    let root = Json::parse_object(payload).ok_or(Error::UpstreamChanged)?;
    let [err_code, err_msg, data] = pick!(root, "errCode errMsg data");
    if let Some(code) = err_code.as_i64()
        && code != 0
    {
        let m = err_msg.non_empty().unwrap_or_else(|| "解析失败".into());
        return Err(Error::ContentUnavailable(m));
    }
    let data = data.obj().ok_or(Error::UpstreamChanged)?;
    let [feed_err, feed_info, author_info] = pick!(data, "errMsg feedInfo authorInfo");
    let error_text = feed_error_text(feed_err);
    if !error_text.is_empty() {
        return Err(Error::ContentUnavailable(error_text));
    }
    let feed_info = feed_info.obj().ok_or(Error::UpstreamChanged)?;
    let [desc, cover, h264, h265, video] = pick!(
        feed_info,
        "description coverUrl h264VideoInfo h265VideoInfo videoUrl"
    );
    let content = match desc.as_str().filter(|s| !s.trim().is_empty()) {
        Some(s) => u::clean_lines(&s),
        None => meta.desc.trim().to_owned(),
    };
    let [nickname] = pick!(author_info, "nickname");
    let author = nickname.non_empty().or_else(|| meta.author.clone());
    let base = base_url();
    let thumb = cover
        .as_str()
        .and_then(|s| u::normalize_media_url(&s, base, is_reviewed_media_host))
        .or_else(|| {
            meta.cover_url
                .as_deref()
                .and_then(|s| u::normalize_media_url(s, base, is_reviewed_media_host))
        });
    let mut urls = Vec::with_capacity(3);
    for raw in [h264.get("videoUrl"), video, h265.get("videoUrl")] {
        if let Some(s) = raw.as_str()
            && let Some(url) = u::normalize_media_url(&s, base, is_reviewed_media_host)
        {
            u::push_uniq(&mut urls, url);
        }
    }
    if urls.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let primary = urls.remove(0);
    Ok(Post::build(
        PlatformId::WechatChannels,
        id.to_owned(),
        content,
        raw_url.to_string(),
        author,
        vec![MediaItem::video(primary, thumb, 0, 0, None, urls)],
    ))
}

fn feed_error_text(j: Json<'_>) -> String {
    if let Some(s) = j.as_str() {
        return u::strip_html_fragment(&s).trim().to_owned();
    }
    let [title, content] = pick!(j, "title content");
    let mut parts = Vec::new();
    for p in [title, content] {
        if let Some(s) = p.as_str() {
            let stripped = u::strip_html_fragment(&s);
            let t = stripped.trim();
            if !t.is_empty() {
                parts.push(t.to_owned());
            }
        }
    }
    parts.join(" ")
}

pub fn is_reviewed_media_host(h: &str) -> bool {
    u::host_matches(
        h,
        "finder.video.qq.com finder.video.wechat.com findermp.video.qq.com findermp.video.wechat.com",
        "",
    )
}

fn base_url() -> &'static Url {
    static BASE: OnceLock<Url> = OnceLock::new();
    BASE.get_or_init(|| Url::parse("https://channels.weixin.qq.com/").expect("base URL"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wechat_channels_links_and_hosts() {
        let ok = "\
https://weixin.qq.com/sph/AsY73ArUoY=>https://weixin.qq.com/sph/AsY73ArUoY
http://www.weixin.qq.com/sph/AsY73ArUoY=>https://weixin.qq.com/sph/AsY73ArUoY
https://channels.weixin.qq.com/finder-preview/pages/sph?id=AsY73ArUoY=>https://weixin.qq.com/sph/AsY73ArUoY
https://channels.weixin.qq.com/finder-preview/pages/sph?theme=dark&id=AsY73ArUoY=>https://weixin.qq.com/sph/AsY73ArUoY
weixin.qq.com/sph/AsY73ArUoY=>https://weixin.qq.com/sph/AsY73ArUoY
分享一个视频 https://weixin.qq.com/sph/AsY73ArUoY。=>https://weixin.qq.com/sph/AsY73ArUoY";
        let bad = "https://weixin.qq.com/sph/ \
https://weixin.qq.com/sph/AsY73ArUoY/extra \
https://weixin.qq.com/web/pages/feed?id=AsY73ArUoY \
https://channels.weixin.qq.com/finder-preview/pages/sph \
https://channels.weixin.qq.com/finder-preview/pages/sph?id= \
https://channels.weixin.qq.com/finder-preview/pages/feed?id=AsY73ArUoY \
https://evil-weixin.qq.com/sph/AsY73ArUoY \
https://weixin.qq.com.evil.test/sph/AsY73ArUoY \
https://example.com/sph/AsY73ArUoY";
        u::check_links(
            extract,
            is_reviewed_media_host,
            "finder.video.qq.com",
            "finder.video.qq.com.evil.test wx.qlogo.cn evil.example.com",
            ok,
            bad,
        );
    }

    #[test]
    fn playable_url_query_parsing() {
        let (token, eid) = parse_playable_url(
            "https://channels.weixin.qq.com/finder-preview/pages/feed?token=a%2Bb%3D&eid=export%2Fabc",
        )
        .unwrap();
        assert_eq!((token.as_str(), eid.as_str()), ("a+b=", "export/abc"));
        assert!(parse_playable_url("https://channels.weixin.qq.com/feed").is_err());
        assert!(parse_playable_url("not a url").is_err());
    }
}
