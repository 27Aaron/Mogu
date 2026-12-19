//! Weixin Open Platform QR login for Yuanbao credentials.

use std::{
    future::Future,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU16, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use regex::Regex;
use reqwest::{
    Client, Proxy,
    cookie::{CookieStore, Jar},
    header::{ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, ORIGIN, REFERER, USER_AGENT},
    redirect::Policy,
};
use serde::Serialize;
use serde_json::Value;
use url::Url;
use uuid::Uuid;

use crate::{
    Error, Result,
    auth::{CookieCredential, CredentialStatus},
    platforms::util::{map_network_error, read_body_limited},
};

use super::{
    api::integer_at,
    hosts::{SEC_CH_UA_VALUE, USER_AGENT_VALUE},
    resolver::assess_yuanbao_cookie,
};

const WEIXIN_APP_ID: &str = "wx12b75947931a04ec";
const WEIXIN_QRCONNECT_URL: &str = "https://open.weixin.qq.com/connect/qrconnect";
const WEIXIN_QR_IMAGE_ORIGIN: &str = "https://open.weixin.qq.com";
const WEIXIN_QR_POLL_URL: &str = "https://lp.open.weixin.qq.com/connect/l/qrconnect";
const YUANBAO_LOGIN_URL: &str = "https://yuanbao.tencent.com/api/joint/login";
const YUANBAO_SCAN_URL: &str = "https://yuanbao.tencent.com/scan";
const YUANBAO_ORIGIN: &str = "https://yuanbao.tencent.com";
const YUANBAO_REFERER: &str = "https://yuanbao.tencent.com/chat/naQivTmsDa";
const MAX_QR_PAGE_BYTES: usize = 512 * 1024;
const MAX_QR_IMAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_POLL_BYTES: usize = 16 * 1024;
const MAX_LOGIN_BYTES: usize = 256 * 1024;
const NO_LAST_STATUS: u16 = 0;
/// Weixin confirms quickly once the QR code has been scanned.
const CONFIRM_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Consecutive unreadable polls tolerated before the wait gives up.
///
/// A small bound rides out one timeout, 5xx, or garbled body without turning
/// a persistent upstream failure into a blind retry loop.
const MAX_CONSECUTIVE_POLL_FAILURES: u32 = 3;

/// Short-lived QR session whose active login URL is redacted from [`Debug`].
pub struct QrLoginSession {
    client: Client,
    cookies: Arc<Jar>,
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

impl std::fmt::Debug for QrLoginSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("QrLoginSession")
            .field("qrcode", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// Weixin QR authorization state.
#[derive(Debug, Clone)]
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
    Success(CookieCredential),
}

/// Starts Yuanbao login and downloads its Weixin QR image.
pub async fn start_web_qr_login() -> Result<QrLoginSession> {
    start_web_qr_login_with_proxy(None).await
}

/// Like [`start_web_qr_login`], routing login traffic through `proxy` when configured.
pub async fn start_web_qr_login_with_proxy(proxy: Option<&Url>) -> Result<QrLoginSession> {
    let cookies = Arc::new(Jar::default());
    let client = login_client(Arc::clone(&cookies), proxy)?;
    let nonce = Uuid::new_v4().simple().to_string();
    let callback_url = callback_url(&nonce)?;
    let connect_url = qrconnect_url(&callback_url, now_millis()?)?;

    let response = client
        .get(connect_url.clone())
        .header(
            ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
        .header(USER_AGENT, USER_AGENT_VALUE)
        .header(REFERER, YUANBAO_REFERER)
        .send()
        .await
        .map_err(|error| qr_network_error(&error))?;
    ensure_success(
        response.status(),
        crate::i18n::t("platform.weixin_channels.action_qr_page"),
    )?;
    let page = read_body_limited(response, MAX_QR_PAGE_BYTES, qr_network_error).await?;
    let page = std::str::from_utf8(&page).map_err(|_| Error::UpstreamChanged)?;
    let uuid = qrcode_uuid_from_page(page).ok_or(Error::UpstreamChanged)?;

    let qrcode_url = Url::parse(&format!("{WEIXIN_QR_IMAGE_ORIGIN}/connect/qrcode/{uuid}"))
        .map_err(|_| Error::UpstreamChanged)?;
    let response = client
        .get(qrcode_url.clone())
        .header(ACCEPT, "image/avif,image/webp,image/apng,image/*,*/*;q=0.8")
        .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
        .header(USER_AGENT, USER_AGENT_VALUE)
        .header(REFERER, connect_url.as_str())
        .send()
        .await
        .map_err(|error| qr_network_error(&error))?;
    ensure_success(
        response.status(),
        crate::i18n::t("platform.weixin_channels.action_qr_image"),
    )?;
    if response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| !value.starts_with("image/"))
    {
        return Err(Error::UpstreamChanged);
    }
    let qrcode_image = read_body_limited(response, MAX_QR_IMAGE_BYTES, qr_network_error).await?;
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
    let mut endpoint = Url::parse(WEIXIN_QR_POLL_URL).map_err(|_| {
        Error::Config(crate::i18n::t("platform.weixin_channels.login_poll_url_invalid").into())
    })?;
    {
        let mut query = endpoint.query_pairs_mut();
        query.append_pair("uuid", &session.uuid);
        let last = session.last_status.load(Ordering::Relaxed);
        if last != NO_LAST_STATUS {
            query.append_pair("last", &last.to_string());
        }
    }

    let response = session
        .client
        .get(endpoint)
        .header(ACCEPT, "*/*")
        .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
        .header(USER_AGENT, USER_AGENT_VALUE)
        .header(REFERER, session.connect_url.as_str())
        .send()
        .await
        .map_err(|error| poll_network_error(&error))?;
    ensure_success(
        response.status(),
        crate::i18n::t("platform.weixin_channels.action_qr_poll"),
    )?;
    let body = read_body_limited(response, MAX_POLL_BYTES, poll_network_error).await?;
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
        // Not a transport failure: Weixin answered, but with a state that
        // leaves the QR session unusable.
        500 => Err(login_unavailable(crate::i18n::t(
            "platform.weixin_channels.login_qr_abnormal",
        ))),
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
) -> Result<CookieCredential> {
    wait_for_login(|| poll_outcome(session), poll_interval, overall_timeout).await
}

/// Polls until [`PollTracker`] stops or the deadline passes.
async fn wait_for_login<F, Fut>(
    mut poll: F,
    poll_interval: Duration,
    overall_timeout: Duration,
) -> Result<CookieCredential>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = PollOutcome>,
{
    let deadline = tokio::time::Instant::now()
        .checked_add(overall_timeout)
        .ok_or_else(|| {
            Error::Config(crate::i18n::t("platform.bilibili.login_qr_timeout_overflow").into())
        })?;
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
        let (delay, event) = match tracker.decide(outcome, poll_interval) {
            PollDecision::Continue { delay, event } => (delay, event),
            PollDecision::Stop(result) => return result,
        };
        if let Some(event) = event {
            tracing::info!("{event}");
        }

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
    scanned: bool,
    cancelled: bool,
}

/// What the wait loop does after one poll attempt.
enum PollDecision {
    /// Sleep for `delay` before polling again, optionally logging `event`.
    Continue {
        delay: Duration,
        event: Option<&'static str>,
    },
    /// Stop polling and return this result.
    Stop(Result<CookieCredential>),
}

impl PollTracker {
    /// Decides how the wait loop reacts to one poll attempt.
    fn decide(&mut self, outcome: PollOutcome, poll_interval: Duration) -> PollDecision {
        match outcome {
            PollOutcome::Status(QrPollStatus::Success(cookie)) => PollDecision::Stop(Ok(cookie)),
            PollOutcome::Status(QrPollStatus::Expired) => PollDecision::Stop(Err(
                login_unavailable(crate::i18n::t("platform.bilibili.login_qr_expired")),
            )),
            PollOutcome::Failed(error) => PollDecision::Stop(Err(error)),
            PollOutcome::Status(QrPollStatus::WaitingScan) => self.saw_state(poll_interval, None),
            PollOutcome::Status(QrPollStatus::WaitingConfirm) => {
                let event = (!self.scanned).then_some("yuanbao qr: scanned, waiting for confirm");
                self.scanned = true;
                self.saw_state(CONFIRM_POLL_INTERVAL, event)
            }
            PollOutcome::Status(QrPollStatus::Cancelled) => {
                let event = (!self.cancelled)
                    .then_some("yuanbao qr: confirmation cancelled, waiting for another scan");
                self.cancelled = true;
                self.saw_state(poll_interval, event)
            }
            PollOutcome::Unreadable(error) => {
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                if self.consecutive_failures >= MAX_CONSECUTIVE_POLL_FAILURES {
                    return PollDecision::Stop(Err(error));
                }
                self.last_error = Some(error);
                PollDecision::Continue {
                    delay: poll_interval,
                    event: Some("yuanbao qr: poll unreadable, retrying"),
                }
            }
        }
    }

    /// Records a readable QR state, which proves the session is still alive.
    fn saw_state(&mut self, delay: Duration, event: Option<&'static str>) -> PollDecision {
        self.consecutive_failures = 0;
        self.last_error = None;
        PollDecision::Continue { delay, event }
    }

    /// The error to return once the deadline passes: the most recent
    /// unreadable poll when there was one, otherwise the scan timeout.
    fn deadline_error(&mut self) -> Error {
        self.last_error.take().unwrap_or_else(|| {
            login_unavailable(crate::i18n::t("platform.bilibili.login_qr_timeout"))
        })
    }
}

/// A login failure that Yuanbao or Weixin reported, or a QR session that ran
/// out. None of these are network failures.
fn login_unavailable(message: impl Into<String>) -> Error {
    Error::PlatformUnavailable(message.into())
}

#[derive(Serialize)]
struct JointLoginRequest<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(rename = "jsCode")]
    js_code: &'a str,
    appid: &'static str,
    #[serde(rename = "apiFeature")]
    api_feature: &'static str,
}

async fn exchange_code_for_cookie(
    session: &QrLoginSession,
    authorization_code: &str,
) -> Result<CookieCredential> {
    let endpoint = Url::parse(YUANBAO_LOGIN_URL).map_err(|_| {
        Error::Config(crate::i18n::t("platform.weixin_channels.login_url_invalid").into())
    })?;
    let response = session
        .client
        .post(endpoint)
        .header(ACCEPT, "application/json, text/plain, */*")
        .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, YUANBAO_ORIGIN)
        .header(REFERER, session.callback_url.as_str())
        .header(USER_AGENT, USER_AGENT_VALUE)
        .header("sec-ch-ua", SEC_CH_UA_VALUE)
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
        .json(&JointLoginRequest {
            kind: "wx",
            js_code: authorization_code,
            appid: WEIXIN_APP_ID,
            api_feature: "team",
        })
        .send()
        .await
        .map_err(|error| login_network_error(&error))?;
    ensure_success(
        response.status(),
        crate::i18n::t("platform.weixin_channels.action_exchange"),
    )?;
    let body = read_body_limited(response, MAX_LOGIN_BYTES, login_network_error).await?;
    let value: Value = serde_json::from_slice(&body).map_err(|_| Error::UpstreamChanged)?;

    if let Some(error) = login_response_error(&value) {
        return Err(error);
    }

    if let Some(cookie) = credential_from_jar(&session.cookies)? {
        return Ok(cookie);
    }

    Err(missing_cookie_error(&value))
}

/// Explains a confirmed scan that produced no login cookie.
fn missing_cookie_error(value: &Value) -> Error {
    let data = value.get("data").unwrap_or(&Value::Null);
    // "registrered" is the upstream field name, misspelling included.
    if data.get("registrered").and_then(Value::as_bool) == Some(false) {
        return login_unavailable(crate::i18n::t(
            "platform.weixin_channels.login_need_binding",
        ));
    }
    if data
        .get("subToken")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.is_empty())
    {
        return login_unavailable(crate::i18n::t(
            "platform.weixin_channels.login_need_identity",
        ));
    }

    login_unavailable(crate::i18n::t(
        "platform.weixin_channels.login_missing_cookie",
    ))
}

fn login_client(cookies: Arc<Jar>, proxy: Option<&Url>) -> Result<Client> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(35))
        .https_only(true)
        .redirect(Policy::custom(|attempt| {
            let same_host = attempt
                .previous()
                .first()
                .and_then(Url::host_str)
                .zip(attempt.url().host_str())
                .is_some_and(|(initial, next)| initial.eq_ignore_ascii_case(next));
            if attempt.previous().len() >= 4 || !same_host || !is_allowed_login_url(attempt.url()) {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .cookie_provider(cookies);
    if let Some(proxy_url) = proxy {
        let parsed = Proxy::all(proxy_url.as_str()).map_err(|_| {
            Error::Config(crate::i18n::t("platform.err.proxy_invalid_format").into())
        })?;
        builder = builder.proxy(parsed);
    } else {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|_| {
        Error::Config(crate::i18n::t("platform.weixin_channels.login_client_init").into())
    })
}

fn is_allowed_login_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            [
                "open.weixin.qq.com",
                "lp.open.weixin.qq.com",
                "yuanbao.tencent.com",
            ]
            .iter()
            .any(|allowed| host.eq_ignore_ascii_case(allowed))
        })
}

fn callback_url(nonce: &str) -> Result<Url> {
    let mut url = Url::parse(YUANBAO_SCAN_URL).map_err(|_| {
        Error::Config(crate::i18n::t("platform.weixin_channels.login_callback_invalid").into())
    })?;
    url.query_pairs_mut().append_pair("nonce", nonce);
    Ok(url)
}

fn qrconnect_url(callback_url: &Url, timestamp: u128) -> Result<Url> {
    let mut url = Url::parse(WEIXIN_QRCONNECT_URL).map_err(|_| {
        Error::Config(crate::i18n::t("platform.weixin_channels.login_weixin_url_invalid").into())
    })?;
    url.query_pairs_mut()
        .append_pair("appid", WEIXIN_APP_ID)
        .append_pair("scope", "snsapi_login")
        .append_pair("redirect_uri", callback_url.as_str())
        // Verbatim upstream OAuth state value; do not rename it.
        .append_pair("state", "wechat_login")
        .append_pair("login_type", "jssdk")
        .append_pair("self_redirect", "false")
        .append_pair("style", "white")
        .append_pair("ts", &timestamp.to_string());
    Ok(url)
}

fn qrcode_uuid_from_page(page: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"/connect/qrcode/([0-9A-Za-z_-]{8,128})"#)
            .expect("constant QR image regex must compile")
    })
    .captures(page)
    .and_then(|captures| captures.get(1))
    .map(|value| value.as_str().to_owned())
}

fn parse_poll_response(body: &str) -> Result<(u16, Option<String>)> {
    static STATUS_RE: OnceLock<Regex> = OnceLock::new();
    static CODE_RE: OnceLock<Regex> = OnceLock::new();
    let status = STATUS_RE
        .get_or_init(|| {
            Regex::new(r#"wx_errcode\s*=\s*(\d+)"#)
                .expect("constant Weixin status regex must compile")
        })
        .captures(body)
        .and_then(|captures| captures.get(1))
        .and_then(|value| value.as_str().parse::<u16>().ok())
        .ok_or(Error::UpstreamChanged)?;
    let code = CODE_RE
        .get_or_init(|| {
            Regex::new(r#"wx_code\s*=\s*['\"]([^'\"]*)['\"]"#)
                .expect("constant Weixin code regex must compile")
        })
        .captures(body)
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str().to_owned());
    Ok((status, code))
}

fn credential_from_jar(jar: &Jar) -> Result<Option<CookieCredential>> {
    // Cookies set by the login endpoint without a `Path` attribute are scoped
    // to `/api/joint` (the RFC 6265 default) and invisible to the bare origin.
    // The login URL matches everything the origin would, plus those.
    let login_url = Url::parse(YUANBAO_LOGIN_URL).map_err(|_| {
        Error::Config(crate::i18n::t("platform.weixin_channels.login_url_invalid").into())
    })?;
    let Some(header) = jar.cookies(&login_url) else {
        return Ok(None);
    };
    let header = header.to_str().map_err(|_| Error::UpstreamChanged)?;
    if assess_yuanbao_cookie(header) != CredentialStatus::Present {
        return Ok(None);
    }
    Ok(CookieCredential::new(header.to_owned()))
}

/// The failure Yuanbao reported for a code exchange, if it reported one.
fn login_response_error(value: &Value) -> Option<Error> {
    let root_code = integer_at(value, "code");
    if root_code.is_some_and(|code| code != 0) {
        return Some(upstream_login_failure(response_message(value)));
    }

    let error = value.get("error")?;
    if error.is_null() {
        return None;
    }
    let error_code = integer_at(error, "code");
    if error_code.is_some_and(|code| code == 0) {
        return None;
    }
    let message = response_message(error);
    if error_code.is_none() && message.is_none() {
        return None;
    }
    Some(upstream_login_failure(message))
}

/// Wraps the sanitized upstream message, or a generic one when none was sent.
fn upstream_login_failure(message: Option<String>) -> Error {
    login_unavailable(
        message
            .unwrap_or_else(|| crate::i18n::t("platform.weixin_channels.login_failed").to_owned()),
    )
}

fn response_message(value: &Value) -> Option<String> {
    let message = ["message", "msg", "errMsg"]
        .into_iter()
        .find_map(|key| value.get(key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|message| !message.is_empty())?;
    let sanitized: String = message
        .chars()
        .filter(|character| !character.is_control())
        .take(256)
        .collect();
    (!sanitized.is_empty()).then_some(sanitized)
}

fn ensure_success(status: reqwest::StatusCode, action: &str) -> Result<()> {
    if status.is_success() {
        return Ok(());
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(Error::RateLimited);
    }
    let code = status.as_u16().to_string();
    Err(Error::Network(crate::i18n::tf(
        "platform.weixin_channels.action_http",
        &[("action", action), ("status", &code)],
    )))
}

fn now_millis() -> Result<u128> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .map_err(|_| Error::Config(crate::i18n::t("platform.err.system_time_before_epoch").into()))
}

fn qr_network_error(error: &reqwest::Error) -> Error {
    map_network_error(
        error,
        crate::i18n::t("platform.weixin_channels.login_qr_request_timeout"),
        crate::i18n::t("platform.weixin_channels.login_connect_failed"),
    )
}

fn poll_network_error(error: &reqwest::Error) -> Error {
    map_network_error(
        error,
        crate::i18n::t("platform.weixin_channels.login_poll_timeout"),
        crate::i18n::t("platform.weixin_channels.login_connect_failed"),
    )
}

fn login_network_error(error: &reqwest::Error) -> Error {
    map_network_error(
        error,
        crate::i18n::t("platform.weixin_channels.login_exchange_timeout"),
        crate::i18n::t("platform.weixin_channels.login_exchange_failed"),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    #[test]
    fn extracts_qrcode_uuid_from_weixin_page() {
        let page = r#"<img class="qrcode" src="/connect/qrcode/041DnvaV3L8MGa1e">"#;
        assert_eq!(
            qrcode_uuid_from_page(page).as_deref(),
            Some("041DnvaV3L8MGa1e")
        );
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
    }

    #[test]
    fn reads_yuanbao_cookie_from_jar() {
        let jar = Jar::default();
        let origin = Url::parse(YUANBAO_ORIGIN).unwrap();
        jar.add_cookie_str("hy_user=user-id; Path=/; Secure", &origin);
        jar.add_cookie_str("hy_token=secret; Path=/; Secure; HttpOnly", &origin);
        let cookie = credential_from_jar(&jar).unwrap().unwrap();
        assert!(cookie.as_str().contains("hy_user=user-id"));
        assert!(cookie.as_str().contains("hy_token=secret"));
    }

    #[test]
    fn reads_login_cookies_scoped_to_the_login_path() {
        let jar = Jar::default();
        // No `Path` attribute: RFC 6265 scopes these cookies to `/api/joint`,
        // which hides them from a lookup with the bare origin.
        let login_url = Url::parse(YUANBAO_LOGIN_URL).unwrap();
        jar.add_cookie_str("hy_user=user-id; Secure", &login_url);
        jar.add_cookie_str("token=session-id; Secure; HttpOnly", &login_url);

        let cookie = credential_from_jar(&jar)
            .unwrap()
            .expect("cookies scoped to the login path must be found");
        assert!(cookie.as_str().contains("hy_user=user-id"));
        assert!(cookie.as_str().contains("token=session-id"));
    }

    #[test]
    fn ignores_a_jar_without_a_complete_login_cookie() {
        let jar = Jar::default();
        assert!(credential_from_jar(&jar).unwrap().is_none());

        let login_url = Url::parse(YUANBAO_LOGIN_URL).unwrap();
        jar.add_cookie_str("hy_user=user-id; Path=/; Secure", &login_url);
        assert!(credential_from_jar(&jar).unwrap().is_none());
    }

    #[test]
    fn maps_wrapped_login_errors_without_dumping_payloads() {
        use serde_json::json;

        let value = json!({
            "error": {"code": "400", "message": "登入碼無效"}
        });
        assert!(matches!(
            login_response_error(&value),
            Some(Error::PlatformUnavailable(message)) if message == "登入碼無效"
        ));
        assert!(login_response_error(&json!({"code": 0, "data": {}})).is_none());
        assert!(login_response_error(&json!({"error": null})).is_none());
        assert!(login_response_error(&json!({"error": {"code": 0}})).is_none());
    }

    #[test]
    fn an_upstream_login_failure_is_not_reported_as_a_network_error() {
        use serde_json::json;

        assert!(matches!(
            login_response_error(&json!({"code": 500, "message": "系統繁忙"})),
            Some(Error::PlatformUnavailable(message)) if message == "系統繁忙"
        ));
        assert!(matches!(
            login_response_error(&json!({"code": 500})),
            Some(Error::PlatformUnavailable(message))
                if message == "Yuanbao login failed; please try again later"
        ));
        assert!(matches!(
            login_response_error(&json!({"error": {"message": "登入碼無效"}})),
            Some(Error::PlatformUnavailable(message)) if message == "登入碼無效"
        ));
    }

    #[test]
    fn explains_a_confirmed_scan_without_a_login_cookie() {
        use serde_json::json;

        let unregistered = json!({"data": {"registrered": false}});
        assert!(matches!(
            missing_cookie_error(&unregistered),
            Error::PlatformUnavailable(message) if message.contains("not yet bound to Yuanbao")
        ));

        let needs_identity = json!({"data": {"subToken": "sub-token"}});
        assert!(matches!(
            missing_cookie_error(&needs_identity),
            Error::PlatformUnavailable(message) if message.contains("choose a login identity")
        ));

        assert!(matches!(
            missing_cookie_error(&json!({"code": 0})),
            Error::PlatformUnavailable(message) if message.contains("no Yuanbao login cookie")
        ));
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
        // An abnormal state is upstream's answer, not a transport failure.
        assert!(matches!(
            state(500),
            Err(Error::PlatformUnavailable(message))
                if message == "Abnormal QR code status; please run login again"
        ));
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

        let cookie = CookieCredential::new("hy_user=u; token=t").unwrap();
        assert!(matches!(
            tracker.decide(PollOutcome::Status(QrPollStatus::Success(cookie)), interval),
            PollDecision::Stop(Ok(_))
        ));
        assert!(matches!(
            tracker.decide(PollOutcome::Status(QrPollStatus::Expired), interval),
            PollDecision::Stop(Err(Error::PlatformUnavailable(message)))
                if message == "QR code expired; please run login again"
        ));
        assert!(matches!(
            tracker.decide(
                PollOutcome::Failed(Error::PlatformUnavailable("登入碼無效".into())),
                interval
            ),
            PollDecision::Stop(Err(Error::PlatformUnavailable(message)))
                if message == "登入碼無效"
        ));
        let Err(abnormal) = poll_state_from(500, None) else {
            panic!("status 500 must be an error");
        };
        assert!(matches!(
            classify_poll_error(abnormal),
            PollOutcome::Failed(Error::PlatformUnavailable(_))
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

        // In a row: every poll before the cap is retried, the one at the cap
        // is returned as the final error.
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

        // Interleaved with readable states, unreadable polls never add up.
        let mut tracker = PollTracker::default();
        for _ in 0..MAX_CONSECUTIVE_POLL_FAILURES {
            assert!(matches!(
                tracker.decide(unreadable(), interval),
                PollDecision::Continue {
                    delay,
                    event: Some(_)
                } if delay == interval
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
            PollDecision::Continue {
                delay,
                event: None
            } if delay == interval
        ));
        // The scan is logged once.
        assert!(matches!(
            tracker.decide(PollOutcome::Status(QrPollStatus::WaitingConfirm), interval),
            PollDecision::Continue {
                delay,
                event: Some(_)
            } if delay == CONFIRM_POLL_INTERVAL
        ));
        assert!(matches!(
            tracker.decide(PollOutcome::Status(QrPollStatus::WaitingConfirm), interval),
            PollDecision::Continue {
                delay,
                event: None
            } if delay == CONFIRM_POLL_INTERVAL
        ));
        assert!(matches!(
            tracker.decide(PollOutcome::Status(QrPollStatus::Cancelled), interval),
            PollDecision::Continue {
                delay,
                event: Some(_)
            } if delay == interval
        ));
    }

    #[test]
    fn tracker_reports_the_last_unreadable_poll_at_the_deadline() {
        let interval = Duration::from_secs(1);
        // The prefix comes from the variant, so this also pins the variant.
        const SCAN_TIMEOUT: &str = "Platform unavailable: QR code scan timed out";

        let mut tracker = PollTracker::default();
        assert_eq!(tracker.deadline_error().to_string(), SCAN_TIMEOUT);

        // A deadline reached right after an unreadable poll is explained by it.
        let mut tracker = PollTracker::default();
        tracker.decide(unreadable(), interval);
        assert_eq!(
            tracker.deadline_error().to_string(),
            "Upstream API structure may have changed"
        );
        // Reporting it consumes it.
        assert_eq!(tracker.deadline_error().to_string(), SCAN_TIMEOUT);

        // A later readable state clears the earlier failure.
        let mut tracker = PollTracker::default();
        tracker.decide(unreadable(), interval);
        tracker.decide(PollOutcome::Status(QrPollStatus::WaitingScan), interval);
        assert_eq!(tracker.deadline_error().to_string(), SCAN_TIMEOUT);
    }

    const INTERVAL: Duration = Duration::from_millis(1);
    const SPARE_TIME: Duration = Duration::from_secs(30);

    /// Drives `wait_for_login` with one outcome per attempt.
    async fn run_scripted(
        script: impl Fn(usize) -> PollOutcome,
        overall_timeout: Duration,
    ) -> (Result<CookieCredential>, usize) {
        let attempts = AtomicUsize::new(0);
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
        let cookie = CookieCredential::new("hy_user=u; token=t").unwrap();
        let expected = cookie.as_str().to_owned();
        let (result, attempts) = run_scripted(
            |attempt| match attempt {
                0 => unreadable(),
                1 => PollOutcome::Status(QrPollStatus::WaitingScan),
                _ => PollOutcome::Status(QrPollStatus::Success(cookie.clone())),
            },
            SPARE_TIME,
        )
        .await;
        assert_eq!(result.unwrap().as_str(), expected);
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
    async fn wait_keeps_going_while_failures_are_not_consecutive() {
        // Far more unreadable polls than the cap, but never two in a row.
        let (result, attempts) = run_scripted(
            |attempt| match attempt {
                29 => PollOutcome::Status(QrPollStatus::Expired),
                attempt if attempt % 2 == 0 => unreadable(),
                _ => PollOutcome::Status(QrPollStatus::WaitingScan),
            },
            SPARE_TIME,
        )
        .await;
        assert!(matches!(
            result,
            Err(Error::PlatformUnavailable(message))
                if message == "QR code expired; please run login again"
        ));
        assert_eq!(attempts, 30);
    }

    #[tokio::test]
    async fn wait_returns_the_last_error_when_the_deadline_passes() {
        let attempts = AtomicUsize::new(0);
        let attempts = &attempts;
        let result = wait_for_login(
            || async move {
                if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                    unreadable()
                } else {
                    // Hangs like a request that never gets a response.
                    std::future::pending::<PollOutcome>().await
                }
            },
            INTERVAL,
            Duration::from_millis(40),
        )
        .await;
        assert!(matches!(result, Err(Error::UpstreamChanged)), "{result:?}");
        assert_eq!(attempts.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn wait_times_out_when_nobody_scans() {
        let (result, _) = run_scripted(
            |_| PollOutcome::Status(QrPollStatus::WaitingScan),
            Duration::from_millis(40),
        )
        .await;
        assert!(
            matches!(
                result,
                Err(Error::PlatformUnavailable(ref message))
                    if message == "QR code scan timed out"
            ),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn wait_does_not_retry_a_failed_code_exchange() {
        let (result, attempts) = run_scripted(
            |_| PollOutcome::Failed(Error::PlatformUnavailable("登入碼無效".into())),
            SPARE_TIME,
        )
        .await;
        assert!(matches!(
            result,
            Err(Error::PlatformUnavailable(message)) if message == "登入碼無效"
        ));
        assert_eq!(attempts, 1);
    }

    #[test]
    fn login_redirects_are_limited_to_expected_https_origins() {
        for raw in [
            "https://open.weixin.qq.com/connect/qrconnect",
            "https://lp.open.weixin.qq.com/connect/l/qrconnect",
            "https://yuanbao.tencent.com/api/joint/login",
        ] {
            assert!(is_allowed_login_url(&Url::parse(raw).unwrap()), "{raw}");
        }
        for raw in [
            "http://open.weixin.qq.com/connect/qrconnect",
            "https://open.weixin.qq.com.evil.test/connect/qrconnect",
            "https://user@yuanbao.tencent.com/api/joint/login",
            "https://yuanbao.tencent.com:8443/api/joint/login",
        ] {
            assert!(!is_allowed_login_url(&Url::parse(raw).unwrap()), "{raw}");
        }
    }
}
