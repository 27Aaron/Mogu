//! Bilibili Passport QR login and session-cookie exchange.

use std::{future::Future, sync::OnceLock, time::Duration};

use reqwest::{
    Client, Proxy,
    cookie::{CookieStore, Jar},
    header::{ACCEPT, ACCEPT_LANGUAGE, HeaderMap, LOCATION, REFERER, SET_COOKIE, USER_AGENT},
    redirect::Policy,
};
use serde_json::Value;
use url::Url;

use crate::{
    Error, Result,
    auth::{CookieCredential, cookie_value, query_string_to_cookie_header},
    platforms::util::{map_network_error, read_body_limited},
};

use super::hosts::USER_AGENT_VALUE;

const GENERATE_URL: &str =
    "https://passport.bilibili.com/x/passport-login/web/qrcode/generate?source=main-fe-header";
const POLL_URL: &str = "https://passport.bilibili.com/x/passport-login/web/qrcode/poll";
const MAX_JSON_BYTES: usize = 64 * 1024;
const MAX_COOKIE_EXCHANGE_REDIRECTS: usize = 8;

/// Session cookies retained from Passport responses.
const KEEP_COOKIE_NAMES: &[&str] = &[
    "SESSDATA",
    "bili_jct",
    "DedeUserID",
    "DedeUserID__ckMd5",
    "sid",
    "bili_ticket",
    "bili_ticket_expires",
];

/// Active Bilibili QR session.
///
/// The login URL embeds the QR key and polling with that key returns the
/// session cookies, so neither may reach [`Debug`](std::fmt::Debug).
#[derive(Clone)]
pub struct QrLoginSession {
    /// URL encoded in the QR code.
    pub url: String,
    /// Key used to poll login status.
    pub qrcode_key: String,
}

impl std::fmt::Debug for QrLoginSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("QrLoginSession")
            .field("url", &"<redacted>")
            .field("qrcode_key", &"<redacted>")
            .finish()
    }
}

/// QR login state.
#[derive(Debug, Clone)]
pub enum QrPollStatus {
    /// Waiting for a scan.
    WaitingScan,
    /// Waiting for confirmation after a scan.
    WaitingConfirm,
    /// The QR code expired.
    Expired,
    /// Login returned a usable cookie.
    Success(CookieCredential),
}

/// Starts a web QR login session.
pub async fn start_web_qr_login() -> Result<QrLoginSession> {
    start_web_qr_login_with_proxy(None).await
}

/// Starts a web QR login session, optionally routing through `proxy`.
pub async fn start_web_qr_login_with_proxy(proxy: Option<&Url>) -> Result<QrLoginSession> {
    let client = passport_client_with_proxy(proxy)?;
    let response = client
        .get(GENERATE_URL)
        .header(ACCEPT, "application/json")
        .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
        .header(USER_AGENT, USER_AGENT_VALUE)
        .header(REFERER, "https://www.bilibili.com/")
        .send()
        .await
        .map_err(|error| {
            map_network_error(
                &error,
                crate::i18n::t("platform.bilibili.login_request_timeout"),
                crate::i18n::t("platform.bilibili.login_connect_failed"),
            )
        })?;

    if !response.status().is_success() {
        let code = response.status().as_u16().to_string();
        return Err(Error::Network(crate::i18n::tf(
            "platform.bilibili.login_http",
            &[("status", &code)],
        )));
    }

    let bytes = read_body_limited(response, MAX_JSON_BYTES, |error| {
        map_network_error(
            error,
            crate::i18n::t("platform.bilibili.login_request_timeout"),
            crate::i18n::t("platform.bilibili.login_connect_failed"),
        )
    })
    .await?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
    if value.get("code").and_then(Value::as_i64).unwrap_or(-1) != 0 {
        return Err(Error::UpstreamChanged);
    }
    let data = value.get("data").ok_or(Error::UpstreamChanged)?;
    let url = data
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 4_096)
        .ok_or(Error::UpstreamChanged)?
        .to_owned();
    let parsed_url = Url::parse(&url).map_err(|_| Error::UpstreamChanged)?;
    if !is_allowed_bilibili_url(&parsed_url) {
        return Err(Error::UpstreamChanged);
    }
    let qrcode_key = data
        .get("qrcode_key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| qrcode_key_from_url(&url))
        .ok_or(Error::UpstreamChanged)?;
    if !valid_qrcode_key(&qrcode_key) {
        return Err(Error::UpstreamChanged);
    }

    Ok(QrLoginSession { url, qrcode_key })
}

/// Polls a QR session once.
pub async fn poll_web_qr_login(qrcode_key: &str) -> Result<QrPollStatus> {
    poll_web_qr_login_with_proxy(qrcode_key, None).await
}

/// Polls a QR session once, optionally routing through `proxy`.
pub async fn poll_web_qr_login_with_proxy(
    qrcode_key: &str,
    proxy: Option<&Url>,
) -> Result<QrPollStatus> {
    let client = passport_client_with_proxy(proxy)?;
    poll_web_qr_login_with_client(&client, qrcode_key).await
}

async fn poll_web_qr_login_with_client(client: &Client, qrcode_key: &str) -> Result<QrPollStatus> {
    let qrcode_key = qrcode_key.trim();
    if !valid_qrcode_key(qrcode_key) {
        return Err(Error::Config(
            crate::i18n::t("platform.bilibili.login_qrcode_key_invalid").into(),
        ));
    }
    let mut endpoint = Url::parse(POLL_URL).map_err(|_| {
        Error::Config(crate::i18n::t("platform.bilibili.login_poll_url_invalid").into())
    })?;
    endpoint
        .query_pairs_mut()
        .append_pair("qrcode_key", qrcode_key)
        .append_pair("source", "main-fe-header");

    let response = client
        .get(endpoint.clone())
        .header(ACCEPT, "application/json")
        .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
        .header(USER_AGENT, USER_AGENT_VALUE)
        .header(REFERER, "https://www.bilibili.com/")
        .send()
        .await
        .map_err(|error| {
            map_network_error(
                &error,
                crate::i18n::t("platform.bilibili.login_poll_timeout"),
                crate::i18n::t("platform.bilibili.login_connect_failed"),
            )
        })?;

    if !response.status().is_success() {
        let code = response.status().as_u16().to_string();
        return Err(Error::Network(crate::i18n::tf(
            "platform.bilibili.login_poll_http",
            &[("status", &code)],
        )));
    }

    // Poll responses may set SESSDATA directly.
    let mut pairs = set_cookie_pairs_for_origin(&endpoint, response.headers());

    let bytes = read_body_limited(response, MAX_JSON_BYTES, |error| {
        map_network_error(
            error,
            crate::i18n::t("platform.bilibili.login_poll_timeout"),
            crate::i18n::t("platform.bilibili.login_connect_failed"),
        )
    })
    .await?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
    let data = value.get("data").ok_or(Error::UpstreamChanged)?;
    let code = data.get("code").and_then(Value::as_i64).unwrap_or(-1);

    match code {
        86101 => Ok(QrPollStatus::WaitingScan),
        86090 => Ok(QrPollStatus::WaitingConfirm),
        86038 => Ok(QrPollStatus::Expired),
        0 => {
            let success_url = data
                .get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && s.len() <= 4_096)
                .ok_or(Error::UpstreamChanged)?;
            let parsed_success_url = Url::parse(success_url).map_err(|_| Error::UpstreamChanged)?;
            if !is_allowed_bilibili_url(&parsed_success_url) {
                return Err(Error::UpstreamChanged);
            }

            // Legacy flows embed SESSDATA in the success URL.
            merge_query_session_pairs(success_url, &mut pairs);

            // Current flows exchange the ticket URL for Set-Cookie.
            if !has_sessdata(&pairs) {
                exchange_success_url_for_cookies(client, success_url, &mut pairs).await?;
            }

            let cookie = credential_from_pairs(&pairs)?;
            Ok(QrPollStatus::Success(cookie))
        }
        _ => Err(Error::UpstreamChanged),
    }
}

/// Consecutive failed polls tolerated before the wait gives up early.
const MAX_CONSECUTIVE_POLL_FAILURES: u32 = 5;

/// Waits for QR success, expiry, or timeout.
///
/// A transient poll failure (timeout, 5xx, an unexpected body) does not end the
/// wait: the QR code stays valid, so polling resumes until the deadline. Only a
/// definitive state or a persistent failure stops it early.
pub async fn wait_web_qr_login(
    qrcode_key: &str,
    poll_interval: Duration,
    overall_timeout: Duration,
) -> Result<CookieCredential> {
    wait_web_qr_login_with_proxy(qrcode_key, poll_interval, overall_timeout, None).await
}

/// Like [`wait_web_qr_login`], routing polls through `proxy` when configured.
pub async fn wait_web_qr_login_with_proxy(
    qrcode_key: &str,
    poll_interval: Duration,
    overall_timeout: Duration,
    proxy: Option<&Url>,
) -> Result<CookieCredential> {
    let client = passport_client_with_proxy(proxy)?;
    wait_for_login(poll_interval, overall_timeout, || {
        poll_web_qr_login_with_client(&client, qrcode_key)
    })
    .await
}

/// What the wait loop does after one poll.
enum PollStep {
    /// Keep polling; the error is returned if time runs out while it persists.
    Continue(Option<Error>),
    /// Stop waiting and return this result.
    Finish(Result<CookieCredential>),
}

/// Decides what to do after one poll.
///
/// A lone failure must not end an interactive login: the user may not have
/// scanned yet, so only a definitive state or too many failures in a row ends
/// the wait. `consecutive_failures` counts the failure being decided.
fn poll_step(outcome: Result<QrPollStatus>, consecutive_failures: u32) -> PollStep {
    match outcome {
        Ok(QrPollStatus::Success(cookie)) => PollStep::Finish(Ok(cookie)),
        Ok(QrPollStatus::Expired) => PollStep::Finish(Err(Error::Network(
            crate::i18n::t("platform.bilibili.login_qr_expired").into(),
        ))),
        Ok(QrPollStatus::WaitingScan | QrPollStatus::WaitingConfirm) => PollStep::Continue(None),
        Err(error)
            if is_transient_poll_error(&error)
                && consecutive_failures < MAX_CONSECUTIVE_POLL_FAILURES =>
        {
            PollStep::Continue(Some(error))
        }
        Err(error) => PollStep::Finish(Err(error)),
    }
}

/// A poll failure is transient when the same request can succeed later, such
/// as a connection problem or an unexpected response. Anything else (an invalid
/// key, for instance) is a configuration problem that polling cannot fix.
fn is_transient_poll_error(error: &Error) -> bool {
    matches!(error, Error::Network(_) | Error::UpstreamChanged)
}

async fn wait_for_login<F, Fut>(
    poll_interval: Duration,
    overall_timeout: Duration,
    mut poll: F,
) -> Result<CookieCredential>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<QrPollStatus>>,
{
    let deadline = tokio::time::Instant::now()
        .checked_add(overall_timeout)
        .ok_or_else(|| {
            Error::Config(crate::i18n::t("platform.bilibili.login_qr_timeout_overflow").into())
        })?;
    let scan_timeout =
        || Error::Network(crate::i18n::t("platform.bilibili.login_qr_timeout").into());
    let mut confirmed = false;
    let mut consecutive_failures = 0;
    let mut last_error = None;
    loop {
        if tokio::time::Instant::now() >= deadline {
            // Report what actually went wrong last instead of a bare timeout.
            return Err(last_error.unwrap_or_else(scan_timeout));
        }
        let outcome = tokio::time::timeout_at(deadline, poll())
            .await
            .unwrap_or_else(|_| Err(scan_timeout()));
        let waiting_confirm = matches!(outcome, Ok(QrPollStatus::WaitingConfirm));
        consecutive_failures = if outcome.is_err() {
            consecutive_failures + 1
        } else {
            0
        };
        match poll_step(outcome, consecutive_failures) {
            PollStep::Continue(error) => last_error = error,
            PollStep::Finish(result) => return result,
        }
        if waiting_confirm && !confirmed {
            tracing::info!("bilibili qr: scanned, waiting for confirm");
            confirmed = true;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        tokio::time::sleep(poll_interval.min(remaining)).await;
    }
}

/// Follows the success URL and collects session cookies.
async fn exchange_success_url_for_cookies(
    client: &Client,
    success_url: &str,
    pairs: &mut Vec<(String, String)>,
) -> Result<()> {
    let mut current = Url::parse(success_url).map_err(|_| Error::UpstreamChanged)?;
    for _ in 0..MAX_COOKIE_EXCHANGE_REDIRECTS {
        if !is_allowed_bilibili_url(&current) {
            return Err(Error::UpstreamChanged);
        }
        let response = client
            .get(current.clone())
            .header(ACCEPT, "*/*")
            .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
            .header(USER_AGENT, USER_AGENT_VALUE)
            .header(REFERER, "https://www.bilibili.com/")
            .send()
            .await
            .map_err(|error| {
                map_network_error(
                    &error,
                    crate::i18n::t("platform.bilibili.login_exchange_timeout"),
                    crate::i18n::t("platform.bilibili.login_exchange_failed"),
                )
            })?;

        merge_pairs(
            pairs,
            set_cookie_pairs_for_origin(&current, response.headers()),
        );
        if has_sessdata(pairs) {
            return Ok(());
        }

        if !response.status().is_redirection() {
            if !response.status().is_success() {
                let code = response.status().as_u16().to_string();
                return Err(Error::Network(crate::i18n::tf(
                    "platform.bilibili.login_poll_http",
                    &[("status", &code)],
                )));
            }
            return Ok(());
        }
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or(Error::UpstreamChanged)?;
        current = current.join(location).map_err(|_| Error::UpstreamChanged)?;
    }
    Err(Error::UpstreamChanged)
}

fn merge_query_session_pairs(success_url: &str, pairs: &mut Vec<(String, String)>) {
    let Ok(url) = Url::parse(success_url) else {
        return;
    };
    let Some(query) = url.query() else {
        return;
    };
    // Ignore non-session ticket parameters.
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if KEEP_COOKIE_NAMES
            .iter()
            .any(|keep| keep.eq_ignore_ascii_case(&name))
        {
            upsert_pair(pairs, name.into_owned(), value.replace(',', "%2C"));
        }
    }
    // Accept legacy query dumps only when structured query parsing found no SESSDATA.
    if !has_sessdata(pairs) {
        let as_header = query_string_to_cookie_header(query);
        if cookie_value(&as_header, "SESSDATA").is_some() {
            for part in as_header.split(';') {
                let part = part.trim();
                if let Some((name, value)) = part.split_once('=')
                    && KEEP_COOKIE_NAMES
                        .iter()
                        .any(|keep| keep.eq_ignore_ascii_case(name))
                {
                    upsert_pair(pairs, name.to_owned(), value.to_owned());
                }
            }
        }
    }
}

#[cfg(test)]
fn set_cookie_pairs(headers: &HeaderMap) -> Vec<(String, String)> {
    let origin = Url::parse("https://passport.bilibili.com/").expect("valid constant origin");
    set_cookie_pairs_for_origin(&origin, headers)
}

fn set_cookie_pairs_for_origin(origin: &Url, headers: &HeaderMap) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for value in headers.get_all(SET_COOKIE) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        // Evaluate each Set-Cookie in an isolated Jar so reqwest's RFC 6265
        // parser rejects expired/Max-Age<=0 deletions without letting a
        // deletion header shadow a valid cookie from the same response.
        let jar = Jar::default();
        jar.add_cookie_str(raw, origin);
        let Some(cookie_header) = jar.cookies(origin) else {
            continue;
        };
        let Ok(pair) = cookie_header.to_str() else {
            continue;
        };
        let Some((name, val)) = pair.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let val = val.trim();
        if name.is_empty() || val.is_empty() {
            continue;
        }
        if KEEP_COOKIE_NAMES
            .iter()
            .any(|keep| keep.eq_ignore_ascii_case(name))
        {
            upsert_pair(&mut out, name.to_owned(), val.to_owned());
        }
    }
    out
}

fn merge_pairs(into: &mut Vec<(String, String)>, from: Vec<(String, String)>) {
    for (name, value) in from {
        upsert_pair(into, name, value);
    }
}

fn upsert_pair(pairs: &mut Vec<(String, String)>, name: String, value: String) {
    if let Some((_, existing)) = pairs
        .iter_mut()
        .find(|(n, _)| n.eq_ignore_ascii_case(&name))
    {
        *existing = value;
    } else {
        pairs.push((name, value));
    }
}

fn has_sessdata(pairs: &[(String, String)]) -> bool {
    pairs
        .iter()
        .any(|(n, v)| n.eq_ignore_ascii_case("SESSDATA") && !v.is_empty())
}

fn credential_from_pairs(pairs: &[(String, String)]) -> Result<CookieCredential> {
    if !has_sessdata(pairs) {
        return Err(Error::Network(
            crate::i18n::t("platform.bilibili.login_missing_sessdata").into(),
        ));
    }
    if pairs.iter().any(|(name, value)| {
        name.is_empty()
            || name.len() > 128
            || value.len() > 8_192
            || name
                .bytes()
                .chain(value.bytes())
                .any(|byte| byte.is_ascii_control() || byte == b';')
    }) {
        return Err(Error::UpstreamChanged);
    }
    let header = pairs
        .iter()
        .map(|(n, v)| format!("{n}={v}"))
        .collect::<Vec<_>>()
        .join("; ");
    CookieCredential::new(header).ok_or(Error::UpstreamChanged)
}

fn qrcode_key_from_url(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    parsed
        .query_pairs()
        .find(|(k, _)| k == "qrcode_key")
        .map(|(_, v)| v.into_owned())
}

fn valid_qrcode_key(key: &str) -> bool {
    (1..=256).contains(&key.len())
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// Restricts Passport-controlled redirects to Bilibili HTTPS origins.
fn is_allowed_bilibili_url(url: &Url) -> bool {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return false;
    }
    url.host_str().is_some_and(|host| {
        !host.ends_with('.')
            && (host.eq_ignore_ascii_case("bilibili.com")
                || host
                    .to_ascii_lowercase()
                    .strip_suffix(".bilibili.com")
                    .is_some_and(|prefix| !prefix.is_empty()))
    })
}

fn passport_client_with_proxy(proxy: Option<&Url>) -> Result<Client> {
    if let Some(proxy_url) = proxy {
        let parsed = Proxy::all(proxy_url.as_str()).map_err(|_| {
            Error::Config(crate::i18n::t("platform.err.proxy_invalid_format").into())
        })?;
        return Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .redirect(Policy::none())
            .proxy(parsed)
            .build()
            .map_err(|_| {
                Error::Config(crate::i18n::t("platform.bilibili.login_client_init").into())
            });
    }
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        // Follow manually to collect every Set-Cookie response.
        .redirect(Policy::none())
        .no_proxy()
        .build()
        .map_err(|_| Error::Config(crate::i18n::t("platform.bilibili.login_client_init").into()))?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn cookie_from_legacy_success_url_query() {
        let mut pairs = Vec::new();
        let url = "https://passport.bilibili.com/x/passport-login/web/crossDomain?DedeUserID=1&SESSDATA=tok%2Cen&bili_jct=jct&gourl=https%3A%2F%2Fwww.bilibili.com";
        merge_query_session_pairs(url, &mut pairs);
        assert!(has_sessdata(&pairs));
        let cookie = credential_from_pairs(&pairs).unwrap();
        assert!(cookie.as_str().contains("SESSDATA=tok%2Cen"));
        assert!(cookie.as_str().contains("bili_jct=jct"));
        assert!(!cookie.as_str().contains("gourl="));
    }

    #[test]
    fn ticket_only_query_is_not_treated_as_session() {
        let mut pairs = Vec::new();
        let url = "https://passport.bilibili.com/x/passport-login/web/crossDomain?ticket=abc&gourl=https%3A%2F%2Fwww.bilibili.com&first_domain=.bilibili.com";
        merge_query_session_pairs(url, &mut pairs);
        assert!(!has_sessdata(&pairs));
        assert!(credential_from_pairs(&pairs).is_err());
    }

    #[test]
    fn set_cookie_headers_yield_sessdata() {
        let mut headers = HeaderMap::new();
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("SESSDATA=secret; Path=/; Domain=.bilibili.com; HttpOnly"),
        );
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("bili_jct=csrf; Path=/; Domain=.bilibili.com"),
        );
        headers.append(SET_COOKIE, HeaderValue::from_static("noise=1; Path=/"));
        let pairs = set_cookie_pairs(&headers);
        assert!(has_sessdata(&pairs));
        let cookie = credential_from_pairs(&pairs).unwrap();
        assert!(cookie.as_str().contains("SESSDATA=secret"));
        assert!(cookie.as_str().contains("bili_jct=csrf"));
        assert!(!cookie.as_str().contains("noise="));
    }

    #[test]
    fn cookie_exchange_urls_are_restricted_to_bilibili_https() {
        for raw in [
            "https://passport.bilibili.com/x/passport-login/web/crossDomain",
            "https://www.bilibili.com/",
            "https://bilibili.com/",
        ] {
            assert!(is_allowed_bilibili_url(&Url::parse(raw).unwrap()), "{raw}");
        }
        for raw in [
            "http://passport.bilibili.com/x",
            "https://passport.bilibili.com.evil.test/x",
            "https://user@passport.bilibili.com/x",
            "https://passport.bilibili.com:8443/x",
        ] {
            assert!(!is_allowed_bilibili_url(&Url::parse(raw).unwrap()), "{raw}");
        }
    }

    #[test]
    fn qrcode_keys_are_bounded_and_header_safe() {
        assert!(valid_qrcode_key("abc_DEF-123"));
        assert!(!valid_qrcode_key(""));
        assert!(!valid_qrcode_key("contains space"));
        assert!(!valid_qrcode_key(&"a".repeat(257)));
    }

    #[test]
    fn cookie_pair_serialization_rejects_delimiter_injection() {
        let pairs = vec![("SESSDATA".to_owned(), "secret; injected=1".to_owned())];
        assert!(credential_from_pairs(&pairs).is_err());
    }

    fn qr_session() -> QrLoginSession {
        QrLoginSession {
            url: "https://passport.bilibili.com/h5-app/passport/login/scan?navhide=1&qrcode_key=8b4e2c7f9d3a41e6&from=".into(),
            qrcode_key: "8b4e2c7f9d3a41e6".into(),
        }
    }

    #[test]
    fn qr_session_debug_redacts_the_login_url_and_key() {
        let debug = format!("{:?}", qr_session());
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("8b4e2c7f9d3a41e6"));
        assert!(!debug.contains("passport.bilibili.com"));
        assert!(!debug.contains("h5-app/passport/login/scan"));
    }

    fn session_cookie() -> QrPollStatus {
        QrPollStatus::Success(CookieCredential::new("SESSDATA=session-secret").unwrap())
    }

    /// Runs the wait loop over a scripted poll sequence on real (millisecond)
    /// time and returns its result with the number of polls made.
    async fn wait_with(outcomes: Vec<Result<QrPollStatus>>) -> (Result<CookieCredential>, u32) {
        let mut outcomes = outcomes.into_iter();
        let mut polls = 0;
        let result = wait_for_login(Duration::from_millis(1), Duration::from_secs(30), || {
            polls += 1;
            std::future::ready(
                outcomes
                    .next()
                    .unwrap_or_else(|| Err(Error::Config("unexpected extra poll".into()))),
            )
        })
        .await;
        (result, polls)
    }

    #[tokio::test]
    async fn transient_poll_failures_do_not_end_the_wait() {
        let (result, polls) = wait_with(vec![
            Err(Error::Network("登入輪詢回傳 HTTP 503".into())),
            Err(Error::UpstreamChanged),
            Ok(QrPollStatus::WaitingScan),
            Err(Error::Network("登入輪詢逾時".into())),
            Ok(QrPollStatus::WaitingConfirm),
            Ok(session_cookie()),
        ])
        .await;
        assert!(result.unwrap().as_str().contains("SESSDATA=session-secret"));
        assert_eq!(polls, 6);
    }

    #[tokio::test]
    async fn failure_cap_counts_consecutive_failures_only() {
        let blip = || Err(Error::Network("登入輪詢逾時".into()));
        let (result, polls) = wait_with(vec![
            blip(),
            blip(),
            blip(),
            blip(),
            Ok(QrPollStatus::WaitingScan),
            blip(),
            blip(),
            blip(),
            blip(),
            Ok(session_cookie()),
        ])
        .await;
        assert!(result.is_ok());
        assert_eq!(polls, 10);
    }

    #[tokio::test]
    async fn persistent_poll_failures_stop_at_the_cap() {
        // A window far longer than the cap proves the loop stopped on its own.
        let mut polls = 0;
        let result = wait_for_login(Duration::from_millis(1), Duration::from_secs(30), || {
            polls += 1;
            std::future::ready(Err(Error::Network("登入輪詢逾時".into())))
        })
        .await;
        assert!(matches!(
            result,
            Err(Error::Network(message)) if message == "登入輪詢逾時"
        ));
        assert_eq!(polls, MAX_CONSECUTIVE_POLL_FAILURES);
    }

    #[tokio::test]
    async fn definitive_poll_errors_return_without_retrying() {
        let (result, polls) =
            wait_with(vec![Err(Error::Config("qrcode_key 格式無效".into()))]).await;
        assert!(matches!(
            result,
            Err(Error::Config(message)) if message == "qrcode_key 格式無效"
        ));
        assert_eq!(polls, 1);
    }

    #[tokio::test]
    async fn expired_qr_codes_return_without_retrying() {
        let (result, polls) = wait_with(vec![Ok(QrPollStatus::Expired)]).await;
        assert!(matches!(
            result,
            Err(Error::Network(message)) if message == "QR code expired; please run login again"
        ));
        assert_eq!(polls, 1);
    }

    #[tokio::test]
    async fn deadline_reports_the_last_poll_error() {
        // 5 ms polls over a 20 ms window stay below the failure cap.
        let mut polls = 0;
        let result = wait_for_login(Duration::from_millis(5), Duration::from_millis(20), || {
            polls += 1;
            std::future::ready(Err(Error::UpstreamChanged))
        })
        .await;
        assert!(matches!(result, Err(Error::UpstreamChanged)));
        assert!(polls >= 1, "the failing poll must have run");
    }

    #[tokio::test]
    async fn deadline_without_failures_is_a_scan_timeout() {
        let result = wait_for_login(Duration::from_millis(2), Duration::from_millis(10), || {
            std::future::ready(Ok(QrPollStatus::WaitingScan))
        })
        .await;
        assert!(matches!(
            result,
            Err(Error::Network(message)) if message == "QR code scan timed out"
        ));
    }

    #[test]
    fn poll_steps_separate_definitive_states_from_transient_failures() {
        let cap = MAX_CONSECUTIVE_POLL_FAILURES;
        assert!(matches!(
            poll_step(Ok(QrPollStatus::WaitingScan), 0),
            PollStep::Continue(None)
        ));
        assert!(matches!(
            poll_step(Ok(QrPollStatus::WaitingConfirm), cap),
            PollStep::Continue(None)
        ));
        assert!(matches!(
            poll_step(Ok(QrPollStatus::Expired), 0),
            PollStep::Finish(Err(Error::Network(_)))
        ));
        assert!(matches!(
            poll_step(Ok(session_cookie()), 0),
            PollStep::Finish(Ok(_))
        ));
        assert!(matches!(
            poll_step(Err(Error::UpstreamChanged), cap - 1),
            PollStep::Continue(Some(Error::UpstreamChanged))
        ));
        assert!(matches!(
            poll_step(Err(Error::Network(String::new())), cap),
            PollStep::Finish(Err(Error::Network(_)))
        ));
        assert!(matches!(
            poll_step(Err(Error::Config(String::new())), 1),
            PollStep::Finish(Err(Error::Config(_)))
        ));
    }

    fn pairs_from_cookies(cookies: &[&str]) -> Vec<(String, String)> {
        let mut headers = HeaderMap::new();
        for cookie in cookies {
            headers.append(SET_COOKIE, HeaderValue::from_str(cookie).unwrap());
        }
        set_cookie_pairs(&headers)
    }

    const SESSION_COOKIE: &str = "SESSDATA=secret%2C19; Path=/; Domain=.bilibili.com; \
        Expires=Fri, 01 Jan 2100 00:00:00 GMT; HttpOnly";
    const DELETION_COOKIE: &str = "SESSDATA=; Path=/; Domain=.bilibili.com; \
        Expires=Thu, 01 Jan 1970 00:00:00 GMT; HttpOnly";

    #[test]
    fn deletion_cookies_never_shadow_a_valid_value_in_either_order() {
        for cookies in [
            [SESSION_COOKIE, DELETION_COOKIE],
            [DELETION_COOKIE, SESSION_COOKIE],
        ] {
            let pairs = pairs_from_cookies(&cookies);
            assert_eq!(pairs, [("SESSDATA".to_owned(), "secret%2C19".to_owned())]);
            assert!(has_sessdata(&pairs));
        }
    }

    #[test]
    fn a_later_deletion_hop_keeps_the_collected_session() {
        let mut pairs = pairs_from_cookies(&[SESSION_COOKIE]);
        merge_pairs(&mut pairs, pairs_from_cookies(&[DELETION_COOKIE]));
        assert!(has_sessdata(&pairs));
    }

    #[test]
    fn expired_and_max_age_cookies_are_deletions() {
        for cookie in [
            "SESSDATA=deleted; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
            "SESSDATA=deleted; Max-Age=0",
            "SESSDATA=deleted; max-age=-1",
            "bili_jct=; Path=/",
        ] {
            assert!(pairs_from_cookies(&[cookie]).is_empty(), "{cookie}");
        }
        assert_eq!(
            pairs_from_cookies(&["bili_jct=csrf; Max-Age=3600"]),
            [("bili_jct".to_owned(), "csrf".to_owned())]
        );
        // Attribute spacing must not hide a deletion.
        assert!(
            pairs_from_cookies(&[
                "SESSDATA=deleted;Expires=Thu, 01 Jan 1970 00:00:00 GMT;Max-Age=0"
            ])
            .is_empty()
        );
    }

    #[test]
    fn cookie_pairs_keep_their_original_trimming() {
        // A stray space must not become part of the credential.
        assert_eq!(
            pairs_from_cookies(&["SESSDATA=abc ; Path=/", " bili_jct=csrf; Path=/"]),
            [
                ("SESSDATA".to_owned(), "abc".to_owned()),
                ("bili_jct".to_owned(), "csrf".to_owned())
            ]
        );
    }

    #[test]
    fn malformed_far_future_expires_does_not_panic_or_drop_cookie() {
        assert_eq!(
            pairs_from_cookies(&[
                "SESSDATA=abc; Expires=Fri, 01 Jan 999999999999 00:00:00 GMT; Path=/"
            ]),
            [("SESSDATA".to_owned(), "abc".to_owned())]
        );
    }
}
