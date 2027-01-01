//! Shared QR-login types, polling loop, and a minimal cookie jar.

use std::fmt;
use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use reqwest::header::{COOKIE, HeaderMap, SET_COOKIE};
use reqwest::{RequestBuilder, StatusCode};
use url::Url;

use crate::error::{Error, Result};

/// Payload rendered in the terminal for a QR login session.
#[derive(Clone)]
pub enum QrPayload {
    Url(String),
    Jpeg(Vec<u8>),
}

impl fmt::Debug for QrPayload {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Url(_) => formatter.write_str("QrPayload::Url(<redacted>)"),
            Self::Jpeg(bytes) => formatter
                .debug_tuple("QrPayload::Jpeg")
                .field(&bytes.len())
                .finish(),
        }
    }
}

/// QR authorization state shared by terminal login flows.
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
    /// The platform returned a usable cookie.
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

/// Polling policy for [`wait_for_login`].
pub(crate) struct WaitOptions {
    pub poll_interval: Duration,
    pub confirm_interval: Option<Duration>,
    pub overall_timeout: Duration,
    pub max_consecutive_failures: u32,
}

/// Polls until success, expiry, a terminal error, or the deadline.
///
/// Transient failures ([`Error::Network`] and [`Error::UpstreamChanged`]) do
/// not end the wait on their own because the QR code may still be valid. They
/// are retried until `max_consecutive_failures` in a row; a readable state
/// resets the counter.
pub(crate) async fn wait_for_login<F, Fut>(mut poll: F, options: WaitOptions) -> Result<String>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<QrPollStatus>>,
{
    let deadline = tokio::time::Instant::now()
        .checked_add(options.overall_timeout)
        .ok_or_else(|| Error::Config("登录超时时间溢出".into()))?;
    let mut consecutive_failures = 0u32;
    let mut last_error: Option<Error> = None;

    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(last_error.take().unwrap_or(Error::LoginRequired));
        }
        let outcome = match tokio::time::timeout_at(deadline, poll()).await {
            Ok(outcome) => outcome,
            Err(_) => return Err(last_error.take().unwrap_or(Error::LoginRequired)),
        };
        let delay = match outcome {
            Ok(QrPollStatus::Success(cookie)) => return Ok(cookie),
            Ok(QrPollStatus::Expired) => return Err(Error::LoginRequired),
            Ok(QrPollStatus::WaitingScan | QrPollStatus::Cancelled) => {
                consecutive_failures = 0;
                last_error = None;
                options.poll_interval
            }
            Ok(QrPollStatus::WaitingConfirm) => {
                consecutive_failures = 0;
                last_error = None;
                options.confirm_interval.unwrap_or(options.poll_interval)
            }
            Err(error) if matches!(error, Error::Network(_) | Error::UpstreamChanged) => {
                consecutive_failures = consecutive_failures.saturating_add(1);
                if consecutive_failures >= options.max_consecutive_failures {
                    return Err(error);
                }
                last_error = Some(error);
                options.poll_interval
            }
            Err(error) => return Err(error),
        };
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        tokio::time::sleep(delay.min(remaining)).await;
    }
}

/// Error mapping shared by login HTTP requests.
pub(crate) fn ensure_success(status: StatusCode, action: &str) -> Result<()> {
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

/// Minimal host/path-scoped cookie jar for login flows.
///
/// Expired or empty deletion cookies are ignored instead of clearing an
/// existing session, so a later deletion hop cannot shadow a valid cookie.
#[derive(Debug, Default)]
pub(crate) struct CookieJar {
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
    pub(crate) fn store(&mut self, url: &Url, headers: &HeaderMap) {
        self.store_with_mode(url, headers, false);
    }

    /// Stores cookies from a trusted login exchange endpoint even when its
    /// `Domain` attribute names a sibling Bilibili host.
    pub(crate) fn store_trusted(&mut self, url: &Url, headers: &HeaderMap) {
        self.store_with_mode(url, headers, true);
    }

    fn store_with_mode(&mut self, url: &Url, headers: &HeaderMap, trust_domain: bool) {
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
                        || (!trust_domain
                            && host != candidate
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
            if !accept || (secure && !https) || remove || raw_value.trim().is_empty() {
                continue;
            }
            self.cookies.retain(|cookie| {
                !(cookie.name == name && cookie.domain == domain && cookie.path == path)
            });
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

    fn matching<'a>(&'a self, url: &Url) -> Vec<&'a JarCookie> {
        let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
            return Vec::new();
        };
        let https = url.scheme() == "https";
        let path = url.path();
        let mut matched: Vec<&JarCookie> = self
            .cookies
            .iter()
            .filter(|cookie| {
                if cookie.value.is_empty() || (cookie.secure && !https) {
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
        matched
    }

    pub(crate) fn header_for(&self, url: &Url) -> Option<String> {
        let mut names: Vec<&str> = Vec::new();
        let mut out = String::new();
        for cookie in self.matching(url) {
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

    pub(crate) fn cookie_pairs(&self, names: &[&str]) -> Vec<(String, String)> {
        let mut seen: Vec<String> = Vec::new();
        let mut out = Vec::new();
        for cookie in &self.cookies {
            if cookie.value.is_empty()
                || !names
                    .iter()
                    .any(|name| cookie.name.eq_ignore_ascii_case(name))
            {
                continue;
            }
            if seen
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&cookie.name))
            {
                continue;
            }
            seen.push(cookie.name.clone());
            out.push((cookie.name.clone(), cookie.value.clone()));
        }
        out
    }
}

fn default_cookie_path(path: &str) -> String {
    match path.rfind('/') {
        Some(index) if index > 0 => path[..index].to_owned(),
        _ => "/".to_owned(),
    }
}

pub(crate) fn with_jar(
    request: RequestBuilder,
    jar: &Mutex<CookieJar>,
    url: &Url,
) -> RequestBuilder {
    let header = jar.lock().ok().and_then(|jar| jar.header_for(url));
    match header {
        Some(value) => request.header(COOKIE, value),
        None => request,
    }
}

pub(crate) fn store_cookies(jar: &Mutex<CookieJar>, url: &Url, headers: &HeaderMap) {
    if let Ok(mut guard) = jar.lock() {
        guard.store(url, headers);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use reqwest::header::HeaderValue;

    use super::*;

    #[test]
    fn qr_status_debug_redacts_success_cookie() {
        let status = QrPollStatus::Success("SESSDATA=secret-token".into());
        let debug = format!("{status:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("secret-token"));
    }

    #[test]
    fn cookie_jar_scopes_paths_and_hosts() {
        let login_url = Url::parse("https://yuanbao.tencent.com/api/joint/login").unwrap();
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
    fn cookie_jar_ignores_deletions_and_empty_values() {
        let login_url = Url::parse("https://yuanbao.tencent.com/api/joint/login").unwrap();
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

    #[test]
    fn cookie_jar_deletion_order_never_shadows_valid_cookie() {
        const SESSION: &str = "SESSDATA=secret%2C19; Path=/; Domain=.bilibili.com; \
            Expires=Fri, 01 Jan 2100 00:00:00 GMT; HttpOnly";
        const DELETION: &str = "SESSDATA=; Path=/; Domain=.bilibili.com; \
            Expires=Thu, 01 Jan 1970 00:00:00 GMT; HttpOnly";
        let url =
            Url::parse("https://passport.bilibili.com/x/passport-login/web/qrcode/poll").unwrap();

        for order in [[SESSION, DELETION], [DELETION, SESSION]] {
            let mut headers = HeaderMap::new();
            for line in order {
                headers.append(SET_COOKIE, HeaderValue::from_static(line));
            }
            let mut jar = CookieJar::default();
            jar.store(&url, &headers);
            assert_eq!(
                jar.cookie_pairs(&["SESSDATA"]),
                [("SESSDATA".to_owned(), "secret%2C19".to_owned())]
            );
        }

        // A later deletion response must not erase an already collected login.
        let mut jar = CookieJar::default();
        let mut first = HeaderMap::new();
        first.append(SET_COOKIE, HeaderValue::from_static(SESSION));
        jar.store(&url, &first);
        let mut later = HeaderMap::new();
        later.append(SET_COOKIE, HeaderValue::from_static(DELETION));
        jar.store(&url, &later);
        assert_eq!(
            jar.cookie_pairs(&["SESSDATA"]),
            [("SESSDATA".to_owned(), "secret%2C19".to_owned())]
        );
    }

    #[test]
    fn cookie_jar_parses_deletions_and_trims_values() {
        let url = Url::parse("https://passport.bilibili.com/").unwrap();
        let parse = |lines: &[&str]| {
            let mut headers = HeaderMap::new();
            for line in lines {
                headers.append(SET_COOKIE, HeaderValue::from_str(line).unwrap());
            }
            let mut jar = CookieJar::default();
            jar.store(&url, &headers);
            jar.cookie_pairs(&["SESSDATA", "bili_jct", "bili_ticket", "DedeUserID"])
        };
        assert!(parse(&["SESSDATA=deleted; Max-Age=0"]).is_empty());
        assert!(parse(&["SESSDATA=deleted; max-age=-1"]).is_empty());
        assert!(parse(&["SESSDATA=deleted; Expires=Thu, 01 Jan 1970 00:00:00 GMT"]).is_empty());
        assert!(parse(&["bili_jct=; Path=/"]).is_empty());
        assert_eq!(
            parse(&["bili_jct=csrf; Max-Age=3600"]),
            [("bili_jct".to_owned(), "csrf".to_owned())]
        );
        assert_eq!(
            parse(&["SESSDATA=abc ; Path=/", " bili_jct=csrf; Path=/"]),
            [
                ("SESSDATA".to_owned(), "abc".to_owned()),
                ("bili_jct".to_owned(), "csrf".to_owned())
            ]
        );
        assert_eq!(
            parse(&["SESSDATA=abc; Expires=Fri, 01 Jan 999999999999 00:00:00 GMT; Path=/"]),
            [("SESSDATA".to_owned(), "abc".to_owned())]
        );
        assert_eq!(
            parse(&["bili_ticket=t; Path=/; Domain=.bilibili.com"]),
            [("bili_ticket".to_owned(), "t".to_owned())]
        );
    }

    async fn run_scripted(
        script: impl Fn(usize) -> Result<QrPollStatus>,
        options: WaitOptions,
    ) -> (Result<String>, usize) {
        let attempts = AtomicUsize::new(0);
        let attempts_ref = &attempts;
        let script = &script;
        let result = wait_for_login(
            || async move { script(attempts_ref.fetch_add(1, Ordering::Relaxed)) },
            options,
        )
        .await;
        (result, attempts.load(Ordering::Relaxed))
    }

    fn options(max_consecutive_failures: u32, overall_timeout: Duration) -> WaitOptions {
        WaitOptions {
            poll_interval: Duration::from_millis(1),
            confirm_interval: Some(Duration::from_millis(1)),
            overall_timeout,
            max_consecutive_failures,
        }
    }

    #[tokio::test]
    async fn wait_rides_out_transient_failures() {
        let (result, attempts) = run_scripted(
            |attempt| match attempt {
                0 => Err(Error::Network("timeout".into())),
                1 => Err(Error::UpstreamChanged),
                2 => Ok(QrPollStatus::WaitingScan),
                _ => Ok(QrPollStatus::Success("hy_user=u; token=t".into())),
            },
            options(3, Duration::from_secs(30)),
        )
        .await;
        assert_eq!(result.unwrap(), "hy_user=u; token=t");
        assert_eq!(attempts, 4);
    }

    #[tokio::test]
    async fn wait_gives_up_after_consecutive_failures() {
        let (result, attempts) = run_scripted(
            |_| Err(Error::UpstreamChanged),
            options(3, Duration::from_secs(30)),
        )
        .await;
        assert!(matches!(result, Err(Error::UpstreamChanged)));
        assert_eq!(attempts, 3);
    }

    #[tokio::test]
    async fn wait_does_not_retry_terminal_errors() {
        let (result, attempts) = run_scripted(
            |_| Err(Error::RateLimited),
            options(3, Duration::from_secs(30)),
        )
        .await;
        assert!(matches!(result, Err(Error::RateLimited)));
        assert_eq!(attempts, 1);
    }

    #[tokio::test]
    async fn wait_stops_on_expired_qr() {
        let (result, attempts) = run_scripted(
            |_| Ok(QrPollStatus::Expired),
            options(3, Duration::from_secs(30)),
        )
        .await;
        assert!(matches!(result, Err(Error::LoginRequired)));
        assert_eq!(attempts, 1);
    }

    #[tokio::test]
    async fn wait_resets_failures_after_readable_state() {
        let (result, attempts) = run_scripted(
            |attempt| match attempt {
                0..=3 => Err(Error::Network("blip".into())),
                4 => Ok(QrPollStatus::WaitingScan),
                5..=8 => Err(Error::Network("blip".into())),
                _ => Ok(QrPollStatus::Success("cookie".into())),
            },
            options(5, Duration::from_secs(30)),
        )
        .await;
        assert_eq!(result.unwrap(), "cookie");
        assert_eq!(attempts, 10);
    }

    #[tokio::test]
    async fn wait_returns_last_error_at_deadline() {
        let attempts = AtomicUsize::new(0);
        let attempts_ref = &attempts;
        let result = wait_for_login(
            || async move {
                if attempts_ref.fetch_add(1, Ordering::Relaxed) == 0 {
                    Err(Error::UpstreamChanged)
                } else {
                    std::future::pending::<Result<QrPollStatus>>().await
                }
            },
            options(3, Duration::from_millis(40)),
        )
        .await;
        assert!(matches!(result, Err(Error::UpstreamChanged)));
        assert_eq!(attempts.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn wait_times_out_without_scan() {
        let (result, _) = run_scripted(
            |_| Ok(QrPollStatus::WaitingScan),
            options(3, Duration::from_millis(40)),
        )
        .await;
        assert!(matches!(result, Err(Error::LoginRequired)));
    }
}
