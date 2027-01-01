use std::collections::hash_map::RandomState;
use std::fmt;
use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::{
    ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, COOKIE, HeaderMap, ORIGIN, REFERER, SET_COOKIE,
    USER_AGENT,
};
use reqwest::{Client, Proxy, RequestBuilder, StatusCode, redirect::Policy};
use url::Url;

use crate::cookie::{cookie_value, normalized_opt};
use crate::error::{Error, Result};
use crate::http::{api_client, map_network_error, read_limited, send_limited, with_headers};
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
pub mod login {
    pub use super::{
        QrLoginSession, QrPollStatus, poll_web_qr_login, start_web_qr_login,
        start_web_qr_login_with_proxy, wait_web_qr_login,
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
            "微信视频号解析需要腾讯元宝 Cookie，请先运行 prism login wechat_channels 扫码登录，或使用 prism set cookie wechat_channels 手动配置"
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

// ---------------------------------------------------------------------------
// QR login (Yuanbao via WeChat Open Platform)
// ---------------------------------------------------------------------------

const WEIXIN_APP_ID: &str = "wx12b75947931a04ec";
const WEIXIN_QRCONNECT_URL: &str = "https://open.weixin.qq.com/connect/qrconnect";
const WEIXIN_QR_IMAGE_ORIGIN: &str = "https://open.weixin.qq.com";
const WEIXIN_QR_POLL_URL: &str = "https://lp.open.weixin.qq.com/connect/l/qrconnect";
const YUANBAO_LOGIN_URL: &str = "https://yuanbao.tencent.com/api/joint/login";
const YUANBAO_SCAN_URL: &str = "https://yuanbao.tencent.com/scan";
const YUANBAO_QR_REFERER: &str = "https://yuanbao.tencent.com/chat/naQivTmsDa";
const LOGIN_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/148.0.0.0 Safari/537.36";
const LOGIN_SEC_CH_UA: &str =
    r#""Chromium";v="148", "Google Chrome";v="148", "Not/A)Brand";v="99""#;
const LOGIN_ACCEPT_LANGUAGE: &str = "zh-CN,zh;q=0.9,en;q=0.8";
const MAX_QR_PAGE_BYTES: usize = 512 * 1024;
const MAX_QR_IMAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_POLL_BYTES: usize = 16 * 1024;
const MAX_LOGIN_BYTES: usize = 256 * 1024;
const NO_LAST_STATUS: u16 = 0;
/// Weixin confirms quickly once the QR code has been scanned.
const CONFIRM_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Consecutive unreadable polls tolerated before the wait gives up.
const MAX_CONSECUTIVE_POLL_FAILURES: u32 = 3;

/// Short-lived QR session whose active login URL is redacted from [`Debug`].
pub struct QrLoginSession {
    client: Client,
    cookies: Mutex<CookieJar>,
    connect_url: Url,
    callback_url: Url,
    qrcode_url: Url,
    qrcode_image: Vec<u8>,
    uuid: String,
    last_status: AtomicU16,
}

impl QrLoginSession {
    /// JPEG bytes for the QR code shown to the user.
    pub fn qrcode_image(&self) -> &[u8] {
        &self.qrcode_image
    }

    /// Short-lived QR image URL.
    pub fn qrcode_url(&self) -> &Url {
        &self.qrcode_url
    }
}

impl fmt::Debug for QrLoginSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("QrLoginSession")
            .field("qrcode", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// Weixin QR authorization state.
#[derive(Clone, PartialEq, Eq)]
pub enum QrPollStatus {
    /// Waiting for a scan.
    WaitingScan,
    /// Waiting for confirmation after a scan.
    WaitingConfirm,
    /// Confirmation was rejected; the QR remains reusable.
    Cancelled,
    /// The QR code expired.
    Expired,
    /// Yuanbao returned a usable cookie.
    Success(String),
}

impl fmt::Debug for QrPollStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WaitingScan => formatter.write_str("QrPollStatus::WaitingScan"),
            Self::WaitingConfirm => formatter.write_str("QrPollStatus::WaitingConfirm"),
            Self::Cancelled => formatter.write_str("QrPollStatus::Cancelled"),
            Self::Expired => formatter.write_str("QrPollStatus::Expired"),
            Self::Success(_) => formatter.write_str("QrPollStatus::Success(<redacted>)"),
        }
    }
}

/// Starts Yuanbao login and downloads its Weixin QR image.
pub async fn start_web_qr_login() -> Result<QrLoginSession> {
    start_web_qr_login_with_proxy(None).await
}

/// Like [`start_web_qr_login`], routing login traffic through `proxy` when configured.
pub async fn start_web_qr_login_with_proxy(proxy: Option<&str>) -> Result<QrLoginSession> {
    let client = login_client(proxy)?;
    let cookies = Mutex::new(CookieJar::default());
    let nonce = random_nonce();
    let callback_url = callback_url(&nonce)?;
    let connect_url = qrconnect_url(&callback_url, now_millis()?)?;

    let response = with_jar(
        client
            .get(connect_url.clone())
            .header(
                ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header(ACCEPT_LANGUAGE, LOGIN_ACCEPT_LANGUAGE)
            .header(USER_AGENT, LOGIN_USER_AGENT)
            .header(REFERER, YUANBAO_QR_REFERER)
            .header("sec-ch-ua", LOGIN_SEC_CH_UA)
            .header("sec-ch-ua-mobile", "?0")
            .header("sec-ch-ua-platform", r#""macOS""#)
            .header("sec-fetch-dest", "document")
            .header("sec-fetch-mode", "navigate")
            .header("sec-fetch-site", "same-site"),
        &cookies,
        &connect_url,
    )
    .send()
    .await
    .map_err(map_network_error)?;
    store_cookies(&cookies, &connect_url, response.headers());
    ensure_success(response.status(), "获取登录二维码页面")?;
    let page = read_limited(response, MAX_QR_PAGE_BYTES).await?;
    let page = std::str::from_utf8(&page).map_err(|_| Error::UpstreamChanged)?;
    let uuid = qrcode_uuid_from_page(page).ok_or(Error::UpstreamChanged)?;

    let qrcode_url = Url::parse(&format!("{WEIXIN_QR_IMAGE_ORIGIN}/connect/qrcode/{uuid}"))
        .map_err(|_| Error::UpstreamChanged)?;
    let response = with_jar(
        client
            .get(qrcode_url.clone())
            .header(ACCEPT, "image/avif,image/webp,image/apng,image/*,*/*;q=0.8")
            .header(ACCEPT_LANGUAGE, LOGIN_ACCEPT_LANGUAGE)
            .header(USER_AGENT, LOGIN_USER_AGENT)
            .header(REFERER, connect_url.as_str()),
        &cookies,
        &qrcode_url,
    )
    .send()
    .await
    .map_err(map_network_error)?;
    store_cookies(&cookies, &qrcode_url, response.headers());
    ensure_success(response.status(), "获取登录二维码图片")?;
    if response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| !value.starts_with("image/"))
    {
        return Err(Error::UpstreamChanged);
    }
    let qrcode_image = read_limited(response, MAX_QR_IMAGE_BYTES).await?;
    if qrcode_image.is_empty() {
        return Err(Error::UpstreamChanged);
    }

    Ok(QrLoginSession {
        client,
        cookies,
        connect_url,
        callback_url,
        qrcode_url,
        qrcode_image,
        uuid,
        last_status: AtomicU16::new(NO_LAST_STATUS),
    })
}

/// Polls a QR session once.
pub async fn poll_web_qr_login(session: &QrLoginSession) -> Result<QrPollStatus> {
    match poll_state(session).await? {
        PollState::Qr(status) => Ok(status),
        PollState::Confirmed(code) => exchange_code_for_cookie(session, &code)
            .await
            .map(QrPollStatus::Success),
    }
}

/// QR state reported by one poll, before the authorization code is exchanged.
enum PollState {
    /// A state that needs no further request.
    Qr(QrPollStatus),
    /// The scan was confirmed; the value is the one-time authorization code.
    Confirmed(String),
}

async fn poll_state(session: &QrLoginSession) -> Result<PollState> {
    let mut endpoint = Url::parse(WEIXIN_QR_POLL_URL).map_err(|_| Error::UpstreamChanged)?;
    {
        let mut query = endpoint.query_pairs_mut();
        query.append_pair("uuid", &session.uuid);
        let last = session.last_status.load(Ordering::Relaxed);
        if last != NO_LAST_STATUS {
            query.append_pair("last", &last.to_string());
        }
    }

    let response = with_jar(
        session
            .client
            .get(endpoint.clone())
            .header(ACCEPT, "*/*")
            .header(ACCEPT_LANGUAGE, LOGIN_ACCEPT_LANGUAGE)
            .header(USER_AGENT, LOGIN_USER_AGENT)
            .header(REFERER, session.connect_url.as_str()),
        &session.cookies,
        &endpoint,
    )
    .send()
    .await
    .map_err(map_network_error)?;
    store_cookies(&session.cookies, &endpoint, response.headers());
    ensure_success(response.status(), "查询二维码状态")?;
    let body = read_limited(response, MAX_POLL_BYTES).await?;
    let body = std::str::from_utf8(&body).map_err(|_| Error::UpstreamChanged)?;
    let (status, code) = parse_poll_response(body)?;
    if let Some(last) = remembered_status(status) {
        session.last_status.store(last, Ordering::Relaxed);
    }
    poll_state_from(status, code)
}

/// The `last` value the next poll should send after this Weixin status.
fn remembered_status(status: u16) -> Option<u16> {
    match status {
        408 => Some(NO_LAST_STATUS),
        404 | 403 => Some(status),
        _ => None,
    }
}

/// Maps a Weixin poll status to the QR state it reports.
fn poll_state_from(status: u16, code: Option<String>) -> Result<PollState> {
    match status {
        408 => Ok(PollState::Qr(QrPollStatus::WaitingScan)),
        404 => Ok(PollState::Qr(QrPollStatus::WaitingConfirm)),
        403 => Ok(PollState::Qr(QrPollStatus::Cancelled)),
        402 => Ok(PollState::Qr(QrPollStatus::Expired)),
        405 => Ok(PollState::Confirmed(
            code.filter(|value| !value.is_empty())
                .ok_or(Error::UpstreamChanged)?,
        )),
        500 => Err(Error::LoginRequired),
        _ => Err(Error::UpstreamChanged),
    }
}

/// One poll attempt, classified by whether the QR session survives it.
enum PollOutcome {
    /// Weixin reported a QR state, or the exchange produced a cookie.
    Status(QrPollStatus),
    /// The state could not be read; the QR code is still valid.
    Unreadable(Error),
    /// Terminal failure (unusable QR session, rate limit, or failed code
    /// exchange); polling again cannot recover.
    Failed(Error),
}

fn classify_poll_error(error: Error) -> PollOutcome {
    match error {
        Error::Network(_) | Error::UpstreamChanged => PollOutcome::Unreadable(error),
        other => PollOutcome::Failed(other),
    }
}

async fn poll_outcome(session: &QrLoginSession) -> PollOutcome {
    match poll_state(session).await {
        Err(error) => classify_poll_error(error),
        Ok(PollState::Qr(status)) => PollOutcome::Status(status),
        Ok(PollState::Confirmed(code)) => match exchange_code_for_cookie(session, &code).await {
            Ok(cookie) => PollOutcome::Status(QrPollStatus::Success(cookie)),
            Err(error) => PollOutcome::Failed(error),
        },
    }
}

/// Waits for QR success, expiry, or timeout.
///
/// A poll that cannot read a state (timeout, 5xx, garbled body) does not end
/// the wait on its own, because the QR code may still be valid: the loop keeps
/// polling within the same deadline and gives up only after a few such polls
/// in a row. Success, expiry, and a failed code exchange end it immediately.
pub async fn wait_web_qr_login(
    session: &QrLoginSession,
    poll_interval: Duration,
    overall_timeout: Duration,
) -> Result<String> {
    wait_for_login(|| poll_outcome(session), poll_interval, overall_timeout).await
}

/// Polls until [`PollTracker`] stops or the deadline passes.
async fn wait_for_login<F, Fut>(
    mut poll: F,
    poll_interval: Duration,
    overall_timeout: Duration,
) -> Result<String>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = PollOutcome>,
{
    let deadline = tokio::time::Instant::now()
        .checked_add(overall_timeout)
        .ok_or_else(|| Error::Config("登录超时时间溢出".into()))?;
    let mut tracker = PollTracker::default();

    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(tracker.deadline_error());
        }

        // A poll still in flight at the deadline is abandoned.
        let outcome = match tokio::time::timeout_at(deadline, poll()).await {
            Ok(outcome) => outcome,
            Err(_) => return Err(tracker.deadline_error()),
        };
        let delay = match tracker.decide(outcome, poll_interval) {
            PollDecision::Continue { delay } => delay,
            PollDecision::Stop(result) => return result,
        };

        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        tokio::time::sleep(delay.min(remaining)).await;
    }
}

/// Wait-loop bookkeeping, kept free of I/O so the retry policy is testable.
#[derive(Default)]
struct PollTracker {
    consecutive_failures: u32,
    /// The most recent unreadable poll, reported if the deadline passes next.
    last_error: Option<Error>,
}

/// What the wait loop does after one poll attempt.
enum PollDecision {
    /// Sleep for `delay` before polling again.
    Continue { delay: Duration },
    /// Stop polling and return this result.
    Stop(Result<String>),
}

impl PollTracker {
    /// Decides how the wait loop reacts to one poll attempt.
    fn decide(&mut self, outcome: PollOutcome, poll_interval: Duration) -> PollDecision {
        match outcome {
            PollOutcome::Status(QrPollStatus::Success(cookie)) => PollDecision::Stop(Ok(cookie)),
            PollOutcome::Status(QrPollStatus::Expired) => {
                PollDecision::Stop(Err(Error::LoginRequired))
            }
            PollOutcome::Failed(error) => PollDecision::Stop(Err(error)),
            PollOutcome::Status(QrPollStatus::WaitingScan) => self.saw_state(poll_interval),
            PollOutcome::Status(QrPollStatus::WaitingConfirm) => {
                self.saw_state(CONFIRM_POLL_INTERVAL)
            }
            PollOutcome::Status(QrPollStatus::Cancelled) => self.saw_state(poll_interval),
            PollOutcome::Unreadable(error) => {
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                if self.consecutive_failures >= MAX_CONSECUTIVE_POLL_FAILURES {
                    return PollDecision::Stop(Err(error));
                }
                self.last_error = Some(error);
                PollDecision::Continue {
                    delay: poll_interval,
                }
            }
        }
    }

    /// Records a readable QR state, which proves the session is still alive.
    fn saw_state(&mut self, delay: Duration) -> PollDecision {
        self.consecutive_failures = 0;
        self.last_error = None;
        PollDecision::Continue { delay }
    }

    /// The error to return once the deadline passes: the most recent
    /// unreadable poll when there was one, otherwise the login timeout.
    fn deadline_error(&mut self) -> Error {
        self.last_error.take().unwrap_or(Error::LoginRequired)
    }
}

#[derive(Debug, Default)]
struct CookieJar {
    cookies: Vec<JarCookie>,
}

#[derive(Debug)]
struct JarCookie {
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
}

impl CookieJar {
    fn store(&mut self, url: &Url, headers: &HeaderMap) {
        let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
            return;
        };
        let default_path = default_cookie_path(url.path());
        let https = url.scheme() == "https";
        for value in headers.get_all(SET_COOKIE) {
            let Ok(line) = value.to_str() else { continue };
            let mut parts = line.split(';');
            let Some((name, raw_value)) = parts.next().and_then(|part| part.trim().split_once('='))
            else {
                continue;
            };
            let name = name.trim();
            if name.is_empty()
                || name
                    .bytes()
                    .any(|b| b <= 0x20 || matches!(b, b',' | b';' | b'='))
            {
                continue;
            }
            let (mut domain, mut host_only, mut path, mut secure) =
                (host.clone(), true, default_path.clone(), false);
            let mut accept = true;
            let mut remove = false;
            for attr in parts {
                let attr = attr.trim();
                let Some((key, val)) = attr.split_once('=') else {
                    if attr.eq_ignore_ascii_case("secure") {
                        secure = true;
                    }
                    continue;
                };
                let key = key.trim();
                let val = val.trim();
                if key.eq_ignore_ascii_case("domain") {
                    let candidate = val.trim_start_matches('.').to_ascii_lowercase();
                    if candidate.is_empty()
                        || (host != candidate
                            && !(host.len() > candidate.len()
                                && host.ends_with(&candidate)
                                && host.as_bytes()[host.len() - candidate.len() - 1] == b'.'))
                    {
                        accept = false;
                        break;
                    }
                    domain = candidate;
                    host_only = false;
                } else if key.eq_ignore_ascii_case("path") {
                    if val.starts_with('/') {
                        path = val.to_owned();
                    }
                } else if key.eq_ignore_ascii_case("max-age") {
                    if val.parse::<i64>().is_ok_and(|seconds| seconds <= 0) {
                        remove = true;
                    }
                } else if key.eq_ignore_ascii_case("expires") {
                    if val.contains("1970") {
                        remove = true;
                    }
                } else if key.eq_ignore_ascii_case("secure") {
                    secure = true;
                }
            }
            if !accept || (secure && !https) {
                continue;
            }
            self.cookies.retain(|cookie| {
                !(cookie.name == name && cookie.domain == domain && cookie.path == path)
            });
            if remove || raw_value.trim().is_empty() {
                continue;
            }
            self.cookies.push(JarCookie {
                name: name.to_owned(),
                value: raw_value.trim().to_owned(),
                domain,
                host_only,
                path,
                secure,
            });
        }
    }

    fn header_for(&self, url: &Url) -> Option<String> {
        let host = url.host_str()?.to_ascii_lowercase();
        let https = url.scheme() == "https";
        let path = url.path();
        let mut matched: Vec<&JarCookie> = self
            .cookies
            .iter()
            .filter(|cookie| {
                if cookie.secure && !https {
                    return false;
                }
                let domain_ok = if cookie.host_only {
                    host == cookie.domain
                } else {
                    host == cookie.domain
                        || (host.len() > cookie.domain.len()
                            && host.ends_with(&cookie.domain)
                            && host.as_bytes()[host.len() - cookie.domain.len() - 1] == b'.')
                };
                if !domain_ok {
                    return false;
                }
                path == cookie.path
                    || (path.starts_with(&cookie.path)
                        && (cookie.path.ends_with('/')
                            || path.as_bytes().get(cookie.path.len()) == Some(&b'/')))
            })
            .collect();
        matched.sort_by_key(|cookie| std::cmp::Reverse(cookie.path.len()));
        let mut names: Vec<&str> = Vec::new();
        let mut out = String::new();
        for cookie in matched {
            if names.contains(&cookie.name.as_str()) {
                continue;
            }
            names.push(&cookie.name);
            if !out.is_empty() {
                out.push_str("; ");
            }
            out.push_str(&cookie.name);
            out.push('=');
            out.push_str(&cookie.value);
        }
        (!out.is_empty()).then_some(out)
    }
}

fn default_cookie_path(path: &str) -> String {
    match path.rfind('/') {
        Some(index) if index > 0 => path[..index].to_owned(),
        _ => "/".to_owned(),
    }
}

fn with_jar(request: RequestBuilder, jar: &Mutex<CookieJar>, url: &Url) -> RequestBuilder {
    let header = jar.lock().ok().and_then(|jar| jar.header_for(url));
    match header {
        Some(value) => request.header(COOKIE, value),
        None => request,
    }
}

fn store_cookies(jar: &Mutex<CookieJar>, url: &Url, headers: &HeaderMap) {
    if let Ok(mut guard) = jar.lock() {
        guard.store(url, headers);
    }
}

fn login_client(proxy: Option<&str>) -> Result<Client> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(35))
        .https_only(true)
        .redirect(Policy::none())
        .tcp_nodelay(true)
        .pool_max_idle_per_host(4);
    if let Some(proxy) = proxy.map(str::trim).filter(|value| !value.is_empty()) {
        builder = builder.proxy(
            Proxy::all(proxy).map_err(|error| Error::Config(format!("代理地址无效: {error}")))?,
        );
    }
    builder
        .build()
        .map_err(|error| Error::Network(format!("初始化登录客户端失败: {}", error.without_url())))
}

fn callback_url(nonce: &str) -> Result<Url> {
    let mut url =
        Url::parse(YUANBAO_SCAN_URL).map_err(|_| Error::Config("登录回调地址无效".into()))?;
    url.query_pairs_mut().append_pair("nonce", nonce);
    Ok(url)
}

fn qrconnect_url(callback_url: &Url, timestamp: u128) -> Result<Url> {
    let mut url =
        Url::parse(WEIXIN_QRCONNECT_URL).map_err(|_| Error::Config("微信登录地址无效".into()))?;
    url.query_pairs_mut()
        .append_pair("appid", WEIXIN_APP_ID)
        .append_pair("scope", "snsapi_login")
        .append_pair("redirect_uri", callback_url.as_str())
        .append_pair("state", "wechat_login")
        .append_pair("login_type", "jssdk")
        .append_pair("self_redirect", "false")
        .append_pair("style", "white")
        .append_pair("ts", &timestamp.to_string());
    Ok(url)
}

fn qrcode_uuid_from_page(page: &str) -> Option<String> {
    const NEEDLE: &str = "/connect/qrcode/";
    for (index, _) in page.match_indices(NEEDLE) {
        let rest = &page[index + NEEDLE.len()..];
        let len = rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
            .count();
        if (8..=128).contains(&len) {
            return Some(rest[..len].to_owned());
        }
    }
    None
}

fn parse_poll_response(body: &str) -> Result<(u16, Option<String>)> {
    let status = find_assignment_number(body, "wx_errcode").ok_or(Error::UpstreamChanged)?;
    Ok((status, find_assignment_string(body, "wx_code")))
}

fn find_assignment_number(source: &str, name: &str) -> Option<u16> {
    let index = source.find(name)?;
    let rest = source[index + name.len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let len = rest.bytes().take_while(u8::is_ascii_digit).count();
    (len > 0).then(|| rest[..len].parse().ok()).flatten()
}

fn find_assignment_string(source: &str, name: &str) -> Option<String> {
    let index = source.find(name)?;
    let rest = source[index + name.len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let quote = *rest.as_bytes().first()?;
    if !matches!(quote, b'\'' | b'"') {
        return None;
    }
    let rest = &rest[1..];
    let end = rest.as_bytes().iter().position(|&b| b == quote)?;
    Some(rest[..end].to_owned())
}

fn integer_at(value: Json<'_>, key: &str) -> Option<i64> {
    let field = value.get(key);
    field
        .as_i64()
        .or_else(|| field.as_scalar_str()?.trim().parse::<i64>().ok())
}

fn response_message(value: Json<'_>) -> Option<String> {
    let [message, msg, err_msg] = pick!(value, "message msg errMsg");
    let raw = [message, msg, err_msg]
        .into_iter()
        .find_map(Json::non_empty)?;
    let sanitized: String = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .take(256)
        .collect();
    let trimmed = sanitized.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn login_response_error(root: Json<'_>) -> bool {
    if integer_at(root, "code").is_some_and(|code| code != 0) {
        return true;
    }
    let error = root.get("error");
    if !error.is_obj() {
        return false;
    }
    let code = integer_at(error, "code");
    if code == Some(0) {
        return false;
    }
    code.is_some() || response_message(error).is_some()
}

fn cookie_from_jar(jar: &Mutex<CookieJar>, login_url: &Url) -> Option<String> {
    let header = jar.lock().ok()?.header_for(login_url)?;
    let has_user = cookie_value(&header, "hy_user").is_some();
    let has_session = ["hy_token", "token", "yuanbao_token"]
        .into_iter()
        .any(|name| cookie_value(&header, name).is_some());
    (has_user && has_session).then_some(header)
}

async fn exchange_code_for_cookie(
    session: &QrLoginSession,
    authorization_code: &str,
) -> Result<String> {
    let login_url =
        Url::parse(YUANBAO_LOGIN_URL).map_err(|_| Error::Config("登录地址无效".into()))?;
    let body = format!(
        r#"{{"type":"wx","jsCode":{},"appid":"{WEIXIN_APP_ID}","apiFeature":"team"}}"#,
        serde_json::to_string(authorization_code).map_err(|_| Error::UpstreamChanged)?
    );
    let request = session
        .client
        .post(login_url.clone())
        .header(ACCEPT, "application/json, text/plain, */*")
        .header(ACCEPT_LANGUAGE, LOGIN_ACCEPT_LANGUAGE)
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, YUANBAO_ORIGIN)
        .header(REFERER, session.callback_url.as_str())
        .header(USER_AGENT, LOGIN_USER_AGENT)
        .header("sec-ch-ua", LOGIN_SEC_CH_UA)
        .header("sec-ch-ua-mobile", "?0")
        .header("sec-ch-ua-platform", r#""macOS""#)
        .header("sec-fetch-dest", "empty")
        .header("sec-fetch-mode", "cors")
        .header("sec-fetch-site", "same-origin")
        .header("x-language", "zh-CN")
        .header("x-platform", "mac")
        .header("x-requested-with", "XMLHttpRequest")
        .header("x-source", "web")
        .header("x-web-third-source", "main")
        .header("x-webdriver", "0")
        .header("x-webversion", "2.80.0")
        .body(body);
    let response = with_jar(request, &session.cookies, &login_url)
        .send()
        .await
        .map_err(map_network_error)?;
    store_cookies(&session.cookies, &login_url, response.headers());
    ensure_success(response.status(), "兑换登录凭证")?;
    let payload = read_limited(response, MAX_LOGIN_BYTES).await?;
    let root = Json::parse_object(&payload).ok_or(Error::UpstreamChanged)?;
    if login_response_error(root) {
        return Err(Error::LoginRequired);
    }
    cookie_from_jar(&session.cookies, &login_url).ok_or(Error::LoginRequired)
}

fn ensure_success(status: StatusCode, action: &str) -> Result<()> {
    if status.is_success() {
        return Ok(());
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        return Err(Error::RateLimited);
    }
    Err(Error::Network(format!(
        "{action}失败：上游返回 HTTP {}",
        status.as_u16()
    )))
}

fn random_nonce() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos() as u64);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut first = RandomState::new().build_hasher();
    first.write_u64(now);
    first.write_u64(seq);
    first.write_u32(std::process::id());
    let high = first.finish();
    let mut second = RandomState::new().build_hasher();
    second.write_u64(high);
    second.write_u64(now);
    format!("{high:016x}{:016x}", second.finish())
}

fn now_millis() -> Result<u128> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .map_err(|_| Error::Config("系统时间早于 UNIX 纪元".into()))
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
    #[test]
    fn extracts_qrcode_uuid_from_weixin_page() {
        let page = r#"<img class="qrcode" src="/connect/qrcode/041DnvaV3L8MGa1e">"#;
        assert_eq!(
            qrcode_uuid_from_page(page).as_deref(),
            Some("041DnvaV3L8MGa1e")
        );
        assert!(qrcode_uuid_from_page("/connect/qrcode/short").is_none());
        assert!(qrcode_uuid_from_page("no qr here").is_none());
    }

    #[test]
    fn builds_qrconnect_callback_with_nonce() {
        let callback = callback_url("nonce-123").unwrap();
        let url = qrconnect_url(&callback, 42).unwrap();
        assert_eq!(url.host_str(), Some("open.weixin.qq.com"));
        let query = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(
            query.get("appid").map(|value| value.as_ref()),
            Some(WEIXIN_APP_ID)
        );
        assert_eq!(
            query.get("state").map(|value| value.as_ref()),
            Some("wechat_login")
        );
        assert_eq!(
            query.get("redirect_uri").map(|value| value.as_ref()),
            Some("https://yuanbao.tencent.com/scan?nonce=nonce-123")
        );
    }

    #[test]
    fn parses_weixin_poll_javascript() {
        assert_eq!(
            parse_poll_response("window.wx_errcode=408;window.wx_code='';").unwrap(),
            (408, Some(String::new()))
        );
        assert_eq!(
            parse_poll_response("window.wx_errcode = 405; window.wx_code = \"code_123\";").unwrap(),
            (405, Some("code_123".to_owned()))
        );
        assert!(parse_poll_response("not javascript").is_err());
        assert!(parse_poll_response("window.wx_err=408;").is_err());
    }

    #[test]
    fn cookie_jar_scopes_paths_and_hosts() {
        use reqwest::header::HeaderValue;

        let login_url = Url::parse(YUANBAO_LOGIN_URL).unwrap();
        let mut headers = HeaderMap::new();
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("hy_user=user-id; Secure"),
        );
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("token=session-id; Secure; HttpOnly"),
        );
        let mut jar = CookieJar::default();
        jar.store(&login_url, &headers);
        let header = jar.header_for(&login_url).unwrap();
        assert!(header.contains("hy_user=user-id"));
        assert!(header.contains("token=session-id"));
        assert!(
            jar.header_for(&Url::parse("https://yuanbao.tencent.com/scan").unwrap())
                .is_none()
        );
        assert!(
            jar.header_for(
                &Url::parse("https://evil.yuanbao.tencent.com/api/joint/login").unwrap()
            )
            .is_none()
        );

        let mut domain_headers = HeaderMap::new();
        domain_headers.append(
            SET_COOKIE,
            HeaderValue::from_static("a=1; Domain=.tencent.com; Path=/"),
        );
        jar.store(&login_url, &domain_headers);
        assert!(
            jar.header_for(&Url::parse("https://other.tencent.com/x").unwrap())
                .unwrap()
                .contains("a=1")
        );
    }

    #[test]
    fn requires_user_and_session_cookies_for_login() {
        let login_url = Url::parse(YUANBAO_LOGIN_URL).unwrap();
        let jar = Mutex::new(CookieJar::default());
        assert!(cookie_from_jar(&jar, &login_url).is_none());

        let mut user_only = HeaderMap::new();
        user_only.append(
            SET_COOKIE,
            reqwest::header::HeaderValue::from_static("hy_user=u"),
        );
        jar.lock().unwrap().store(&login_url, &user_only);
        assert!(cookie_from_jar(&jar, &login_url).is_none());

        let mut session = HeaderMap::new();
        session.append(
            SET_COOKIE,
            reqwest::header::HeaderValue::from_static("hy_token=t"),
        );
        jar.lock().unwrap().store(&login_url, &session);
        let cookie = cookie_from_jar(&jar, &login_url).unwrap();
        assert!(cookie.contains("hy_user=u"));
        assert!(cookie.contains("hy_token=t"));
    }

    #[test]
    fn maps_wrapped_login_errors() {
        let has_error =
            |raw: &str| login_response_error(Json::parse_object(raw.as_bytes()).unwrap());
        assert!(has_error(
            r#"{"error":{"code":"400","message":"登录码无效"}}"#
        ));
        assert!(!has_error(r#"{"code":0,"data":{}}"#));
        assert!(!has_error(r#"{"error":null}"#));
        assert!(!has_error(r#"{"error":{"code":0}}"#));
        assert!(has_error(r#"{"code":500,"message":"系统繁忙"}"#));
        assert!(has_error(r#"{"error":{"message":"登录码无效"}}"#));
    }

    #[test]
    fn classifies_poll_statuses() {
        assert_eq!(remembered_status(408), Some(NO_LAST_STATUS));
        assert_eq!(remembered_status(404), Some(404));
        assert_eq!(remembered_status(403), Some(403));
        for status in [402, 405, 500, 503] {
            assert_eq!(remembered_status(status), None, "{status}");
        }

        let state = |status| poll_state_from(status, None);
        assert!(matches!(
            state(408),
            Ok(PollState::Qr(QrPollStatus::WaitingScan))
        ));
        assert!(matches!(
            state(404),
            Ok(PollState::Qr(QrPollStatus::WaitingConfirm))
        ));
        assert!(matches!(
            state(403),
            Ok(PollState::Qr(QrPollStatus::Cancelled))
        ));
        assert!(matches!(
            state(402),
            Ok(PollState::Qr(QrPollStatus::Expired))
        ));
        assert!(matches!(
            poll_state_from(405, Some("code_123".to_owned())),
            Ok(PollState::Confirmed(code)) if code == "code_123"
        ));
        assert!(matches!(
            poll_state_from(405, Some(String::new())),
            Err(Error::UpstreamChanged)
        ));
        assert!(matches!(state(500), Err(Error::LoginRequired)));
        assert!(matches!(state(503), Err(Error::UpstreamChanged)));
    }

    fn unreadable() -> PollOutcome {
        PollOutcome::Unreadable(Error::UpstreamChanged)
    }

    fn is_retry(decision: PollDecision) -> bool {
        matches!(decision, PollDecision::Continue { .. })
    }

    #[test]
    fn tracker_stops_immediately_at_terminal_outcomes() {
        let interval = Duration::from_secs(1);
        let mut tracker = PollTracker::default();

        assert!(matches!(
            tracker.decide(
                PollOutcome::Status(QrPollStatus::Success("hy_user=u; token=t".into())),
                interval
            ),
            PollDecision::Stop(Ok(_))
        ));
        assert!(matches!(
            tracker.decide(PollOutcome::Status(QrPollStatus::Expired), interval),
            PollDecision::Stop(Err(Error::LoginRequired))
        ));
        assert!(matches!(
            tracker.decide(PollOutcome::Failed(Error::LoginRequired), interval),
            PollDecision::Stop(Err(Error::LoginRequired))
        ));
        assert!(matches!(
            classify_poll_error(Error::RateLimited),
            PollOutcome::Failed(Error::RateLimited)
        ));
        assert!(matches!(
            classify_poll_error(Error::Network("timeout".into())),
            PollOutcome::Unreadable(Error::Network(_))
        ));
    }

    #[test]
    fn tracker_retries_unreadable_polls_only_up_to_the_consecutive_cap() {
        let interval = Duration::from_millis(5);
        let mut tracker = PollTracker::default();
        for failure in 1..MAX_CONSECUTIVE_POLL_FAILURES {
            assert!(
                is_retry(tracker.decide(unreadable(), interval)),
                "failure {failure} should be retried"
            );
        }
        assert!(matches!(
            tracker.decide(PollOutcome::Unreadable(Error::Network("last".into())), interval),
            PollDecision::Stop(Err(Error::Network(message))) if message == "last"
        ));

        let mut tracker = PollTracker::default();
        for _ in 0..MAX_CONSECUTIVE_POLL_FAILURES {
            assert!(matches!(
                tracker.decide(unreadable(), interval),
                PollDecision::Continue { delay } if delay == interval
            ));
            assert!(is_retry(tracker.decide(
                PollOutcome::Status(QrPollStatus::WaitingScan),
                interval
            )));
        }
    }

    #[test]
    fn tracker_polls_quickly_while_waiting_for_a_confirmation() {
        let interval = Duration::from_secs(1);
        let mut tracker = PollTracker::default();
        assert!(matches!(
            tracker.decide(PollOutcome::Status(QrPollStatus::WaitingScan), interval),
            PollDecision::Continue { delay } if delay == interval
        ));
        assert!(matches!(
            tracker.decide(PollOutcome::Status(QrPollStatus::WaitingConfirm), interval),
            PollDecision::Continue { delay } if delay == CONFIRM_POLL_INTERVAL
        ));
        assert!(matches!(
            tracker.decide(PollOutcome::Status(QrPollStatus::Cancelled), interval),
            PollDecision::Continue { delay } if delay == interval
        ));
    }

    #[test]
    fn tracker_reports_the_last_unreadable_poll_at_the_deadline() {
        let interval = Duration::from_secs(1);
        let mut tracker = PollTracker::default();
        assert!(matches!(tracker.deadline_error(), Error::LoginRequired));

        let mut tracker = PollTracker::default();
        tracker.decide(unreadable(), interval);
        assert!(matches!(tracker.deadline_error(), Error::UpstreamChanged));
        assert!(matches!(tracker.deadline_error(), Error::LoginRequired));

        let mut tracker = PollTracker::default();
        tracker.decide(unreadable(), interval);
        tracker.decide(PollOutcome::Status(QrPollStatus::WaitingScan), interval);
        assert!(matches!(tracker.deadline_error(), Error::LoginRequired));
    }

    const INTERVAL: Duration = Duration::from_millis(1);
    const SPARE_TIME: Duration = Duration::from_secs(30);

    async fn run_scripted(
        script: impl Fn(usize) -> PollOutcome,
        overall_timeout: Duration,
    ) -> (Result<String>, usize) {
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let attempts = &attempts;
        let script = &script;
        let result = wait_for_login(
            || async move { script(attempts.fetch_add(1, Ordering::Relaxed)) },
            INTERVAL,
            overall_timeout,
        )
        .await;
        (result, attempts.load(Ordering::Relaxed))
    }

    #[tokio::test]
    async fn wait_rides_out_an_unreadable_poll() {
        let (result, attempts) = run_scripted(
            |attempt| match attempt {
                0 => unreadable(),
                1 => PollOutcome::Status(QrPollStatus::WaitingScan),
                _ => PollOutcome::Status(QrPollStatus::Success("hy_user=u; token=t".into())),
            },
            SPARE_TIME,
        )
        .await;
        assert_eq!(result.unwrap(), "hy_user=u; token=t");
        assert_eq!(attempts, 3);
    }

    #[tokio::test]
    async fn wait_gives_up_after_consecutive_unreadable_polls() {
        let (result, attempts) = run_scripted(|_| unreadable(), SPARE_TIME).await;
        assert!(matches!(result, Err(Error::UpstreamChanged)));
        assert_eq!(
            attempts,
            usize::try_from(MAX_CONSECUTIVE_POLL_FAILURES).unwrap()
        );
    }

    #[tokio::test]
    async fn wait_returns_the_last_error_when_the_deadline_passes() {
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let attempts = &attempts;
        let result = wait_for_login(
            || async move {
                if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                    unreadable()
                } else {
                    std::future::pending::<PollOutcome>().await
                }
            },
            INTERVAL,
            Duration::from_millis(40),
        )
        .await;
        assert!(matches!(result, Err(Error::UpstreamChanged)));
        assert_eq!(attempts.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn wait_times_out_when_nobody_scans() {
        let (result, _) = run_scripted(
            |_| PollOutcome::Status(QrPollStatus::WaitingScan),
            Duration::from_millis(40),
        )
        .await;
        assert!(matches!(result, Err(Error::LoginRequired)));
    }

    #[tokio::test]
    async fn wait_does_not_retry_a_failed_code_exchange() {
        let (result, attempts) =
            run_scripted(|_| PollOutcome::Failed(Error::LoginRequired), SPARE_TIME).await;
        assert!(matches!(result, Err(Error::LoginRequired)));
        assert_eq!(attempts, 1);
    }
    #[test]
    fn cookie_jar_drops_deleted_and_empty_cookies() {
        use reqwest::header::HeaderValue;

        let login_url = Url::parse(YUANBAO_LOGIN_URL).unwrap();
        let mut headers = HeaderMap::new();
        for line in [
            "hy_user=; Path=/; Max-Age=0",
            "hy_user=user-id; Secure",
            "hy_token=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
            "hy_token=secret-token; Secure; HttpOnly",
            "hy_source=web; Path=/",
        ] {
            headers.append(SET_COOKIE, HeaderValue::from_static(line));
        }
        let mut jar = CookieJar::default();
        jar.store(&login_url, &headers);
        let header = jar.header_for(&login_url).unwrap();
        assert!(header.contains("hy_user=user-id"));
        assert!(header.contains("hy_token=secret-token"));
        assert!(header.contains("hy_source=web"));
        assert_eq!(header.matches("hy_user=").count(), 1);
        assert_eq!(header.matches("hy_token=").count(), 1);
        assert!(!header.contains("hy_user=;"));
        assert!(!header.contains("hy_token=;"));
    }
}
