use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use mogu::{
    CookieCredential, CredentialStatus, Error, PlatformAuthSpec, Result, assess_cookie_for_platform,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Semaphore, mpsc},
};
use uuid::Uuid;

use crate::ui;

use super::qr;

const MAX_REQUEST_BYTES: usize = 64 * 1024;
const MAX_CONCURRENT_CONNECTIONS: usize = 16;
const CONNECTION_IO_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_BRIDGE_TIMEOUT: Duration = Duration::from_secs(180);

pub(super) async fn run_local_qr_bridge<F>(
    spec: &'static PlatformAuthSpec,
    bind_override: Option<&str>,
    on_save: F,
) -> Result<CookieCredential>
where
    F: Fn(&CookieCredential) -> Result<()> + Send + Sync + 'static,
{
    let bind_addr = resolve_bind_addr(bind_override)?;
    let listener = TcpListener::bind(bind_addr).await.map_err(|error| {
        Error::Terminal(mogu::tf(
            "qr_bridge.bind_failed",
            &[("error", &error.to_string())],
        ))
    })?;
    let local_addr = listener.local_addr().map_err(|error| {
        Error::Terminal(mogu::tf(
            "qr_bridge.local_addr_failed",
            &[("error", &error.to_string())],
        ))
    })?;
    let display_ip = advertise_ip(local_addr.ip());
    let token = generate_one_time_token();
    let url = format_bridge_url(display_ip, local_addr.port(), &token);

    qr::print_qr_or_url(&url);
    ui::note(mogu::tf("qr_bridge.scan_hint", &[("url", &url)]));
    ui::note(spec.cookie_guide());
    ui::note(mogu::t("qr_bridge.lan_note"));

    serve_until_cookie(
        listener,
        spec,
        &token,
        DEFAULT_BRIDGE_TIMEOUT,
        Arc::new(on_save),
    )
    .await
}

fn format_bridge_url(ip: IpAddr, port: u16, token: &str) -> String {
    let authority = SocketAddr::new(ip, port);
    format!("http://{authority}/auth/{token}")
}

async fn serve_until_cookie<F>(
    listener: TcpListener,
    spec: &'static PlatformAuthSpec,
    token: &str,
    timeout: Duration,
    on_save: Arc<F>,
) -> Result<CookieCredential>
where
    F: Fn(&CookieCredential) -> Result<()> + Send + Sync + 'static,
{
    let deadline = tokio::time::Instant::now() + timeout;
    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS));
    let token: Arc<str> = Arc::from(token);
    let saved_gate = Arc::new(AtomicBool::new(false));
    let (tx, mut rx) = mpsc::channel::<CookieCredential>(1);
    let mut tasks = tokio::task::JoinSet::new();

    let result = loop {
        // Reap finished connection tasks so handles do not accumulate over the window.
        while tasks.try_join_next().is_some() {}
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break Err(Error::Expired);
        }
        tokio::select! {
            maybe_cookie = rx.recv() => {
                if let Some(cookie) = maybe_cookie {
                    break Ok(cookie);
                }
            }
            accept = tokio::time::timeout(remaining, listener.accept()) => {
                let (stream, _) = match accept {
                    Ok(Ok(pair)) => pair,
                    Ok(Err(error)) => {
                        break Err(Error::Terminal(mogu::tf(
                            "qr_bridge.conn_error",
                            &[("error", &error.to_string())],
                        )));
                    }
                    Err(_) => break Err(Error::Expired),
                };
                let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                    drop(stream);
                    continue;
                };
                let token = Arc::clone(&token);
                let tx = tx.clone();
                let on_save = Arc::clone(&on_save);
                let saved_gate = Arc::clone(&saved_gate);
                tasks.spawn(async move {
                    let _permit = permit;
                    if let Some(cookie) =
                        handle_connection(stream, spec, &token, on_save, saved_gate).await
                    {
                        let _ = tx.try_send(cookie);
                    }
                });
            }
        }
    };

    tasks.abort_all();
    result
}

async fn handle_connection<F>(
    mut stream: TcpStream,
    spec: &PlatformAuthSpec,
    expected_token: &str,
    on_save: Arc<F>,
    saved_gate: Arc<AtomicBool>,
) -> Option<CookieCredential>
where
    F: Fn(&CookieCredential) -> Result<()> + Send + Sync + 'static,
{
    let (raw, header_end, content_length) =
        match tokio::time::timeout(CONNECTION_IO_TIMEOUT, read_http_request(&mut stream)).await {
            Ok(Ok(req)) => req,
            Ok(Err(HttpReadError::TooLarge)) => {
                let _ = write_response(
                    &mut stream,
                    "413 Payload Too Large",
                    "text/plain; charset=utf-8",
                    mogu::t("qr_bridge.http_payload_too_large"),
                )
                .await;
                return None;
            }
            Ok(Err(HttpReadError::UnsupportedTransfer)) => {
                let _ = write_response(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain; charset=utf-8",
                    mogu::t("qr_bridge.http_bad_request"),
                )
                .await;
                return None;
            }
            _ => return None,
        };

    let Ok(head) = std::str::from_utf8(&raw[..header_end]) else {
        let _ = write_response(
            &mut stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            mogu::t("qr_bridge.http_bad_request"),
        )
        .await;
        return None;
    };
    let body_end = header_end.saturating_add(content_length).min(raw.len());
    let Ok(body) = std::str::from_utf8(&raw[header_end..body_end]) else {
        let _ = write_response(
            &mut stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            mogu::t("qr_bridge.http_bad_request"),
        )
        .await;
        return None;
    };
    let request_line = head.lines().next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    let path = target.split('?').next().unwrap_or(target);

    let Some(candidate_token) = path.strip_prefix("/auth/") else {
        let _ = write_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            mogu::t("qr_bridge.http_not_found"),
        )
        .await;
        return None;
    };
    if !constant_time_eq(candidate_token.as_bytes(), expected_token.as_bytes()) {
        let _ = write_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            mogu::t("qr_bridge.http_not_found"),
        )
        .await;
        return None;
    }

    match method {
        "GET" => {
            let page = render_form_html(spec, None);
            let _ = write_response(&mut stream, "200 OK", "text/html; charset=utf-8", &page).await;
            None
        }
        "POST" => {
            let raw_cookie = extract_form_field(body, "cookie").unwrap_or_default();
            match CookieCredential::parse_flexible(&raw_cookie) {
                Ok(credential) => {
                    let status =
                        assess_cookie_for_platform(spec.platform, Some(credential.as_str()));
                    if status == CredentialStatus::Incomplete {
                        let page =
                            render_form_html(spec, Some(mogu::t("qr_bridge.cookie_incomplete")));
                        let _ = write_response(
                            &mut stream,
                            "400 Bad Request",
                            "text/html; charset=utf-8",
                            &page,
                        )
                        .await;
                        return None;
                    }
                    if saved_gate
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                    {
                        let page = render_success_html(spec);
                        let _ = write_response(
                            &mut stream,
                            "200 OK",
                            "text/html; charset=utf-8",
                            &page,
                        )
                        .await;
                        return None;
                    }
                    let cred_for_save = credential.clone();
                    let save_result =
                        tokio::task::spawn_blocking(move || on_save(&cred_for_save)).await;
                    let save_outcome = match save_result {
                        Ok(res) => res,
                        Err(err) => Err(Error::Terminal(err.to_string())),
                    };
                    if let Err(error) = save_outcome {
                        saved_gate.store(false, Ordering::Release);
                        tracing::warn!(%error, "qr bridge failed to persist cookie");
                        let msg = mogu::tf(
                            "qr_bridge.save_failed",
                            &[("error", mogu::t("cli.action.failed"))],
                        );
                        let page = render_form_html(spec, Some(&msg));
                        let _ = write_response(
                            &mut stream,
                            "500 Internal Server Error",
                            "text/html; charset=utf-8",
                            &page,
                        )
                        .await;
                        return None;
                    }
                    let page = render_success_html(spec);
                    let _ =
                        write_response(&mut stream, "200 OK", "text/html; charset=utf-8", &page)
                            .await;
                    Some(credential)
                }
                Err(error) => {
                    let page = render_form_html(spec, Some(&error.to_string()));
                    let _ = write_response(
                        &mut stream,
                        "400 Bad Request",
                        "text/html; charset=utf-8",
                        &page,
                    )
                    .await;
                    None
                }
            }
        }
        _ => {
            let _ = write_response(
                &mut stream,
                "405 Method Not Allowed",
                "text/plain; charset=utf-8",
                mogu::t("qr_bridge.http_method_not_allowed"),
            )
            .await;
            None
        }
    }
}

enum HttpReadError {
    Io,
    TooLarge,
    UnsupportedTransfer,
}

async fn read_http_request(
    stream: &mut TcpStream,
) -> std::result::Result<(Vec<u8>, usize, usize), HttpReadError> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    let mut header_end: Option<usize> = None;
    let mut content_length: usize = 0;

    loop {
        let n = stream
            .read(&mut chunk)
            .await
            .map_err(|_| HttpReadError::Io)?;
        if n == 0 {
            break;
        }
        if buf.len().saturating_add(n) > MAX_REQUEST_BYTES {
            return Err(HttpReadError::TooLarge);
        }
        buf.extend_from_slice(&chunk[..n]);

        if header_end.is_none()
            && let Some(pos) = find_header_end(&buf)
        {
            if has_chunked_transfer_encoding(&buf[..pos]) {
                return Err(HttpReadError::UnsupportedTransfer);
            }
            header_end = Some(pos);
            content_length = parse_content_length(&buf[..pos]);
            if pos.saturating_add(content_length) > MAX_REQUEST_BYTES {
                return Err(HttpReadError::TooLarge);
            }
        }
        if let Some(end) = header_end
            && buf.len() >= end.saturating_add(content_length)
        {
            break;
        }
    }
    let Some(end) = header_end else {
        return Err(HttpReadError::Io);
    };
    Ok((buf, end, content_length))
}

fn has_chunked_transfer_encoding(header_bytes: &[u8]) -> bool {
    let Ok(head) = std::str::from_utf8(header_bytes) else {
        return false;
    };
    head.lines().skip(1).any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("transfer-encoding")
                && value.to_ascii_lowercase().contains("chunked")
        })
    })
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|pos| pos + 4)
}

fn parse_content_length(header_bytes: &[u8]) -> usize {
    let Ok(head) = std::str::from_utf8(header_bytes) else {
        return 0;
    };
    for line in head.lines().skip(1) {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
            && let Ok(len) = value.trim().parse::<usize>()
        {
            return len;
        }
    }
    0
}

fn extract_form_field(body: &str, key: &str) -> Option<String> {
    url::form_urlencoded::parse(body.as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

async fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
) -> std::io::Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; form-action 'self'\r\n\
         Connection: close\r\n\r\n\
         {body}",
        body.len()
    );
    tokio::time::timeout(CONNECTION_IO_TIMEOUT, async {
        stream.write_all(response.as_bytes()).await?;
        stream.shutdown().await
    })
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "response write timeout"))?
}

fn render_form_html(spec: &PlatformAuthSpec, error_msg: Option<&str>) -> String {
    let html_lang = mogu::current_locale().html_lang();
    let platform_name = spec.platform.display_name();
    let title = escape_html(&mogu::tf(
        "qr_bridge.form_title",
        &[("platform", platform_name)],
    ));
    let heading = escape_html(&mogu::tf(
        "qr_bridge.form_heading",
        &[("platform", platform_name)],
    ));
    let guide = escape_html(spec.cookie_guide());
    let placeholder = escape_html(mogu::t("qr_bridge.form_placeholder"));
    let submit = escape_html(mogu::t("qr_bridge.form_submit"));
    let note = escape_html(mogu::t("qr_bridge.form_note"));
    let error_block = error_msg
        .map(|msg| format!(r#"<div class="err">{}</div>"#, escape_html(msg)))
        .unwrap_or_default();
    format!(
        r#"<!doctype html>
<html lang="{html_lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<style>
body{{font-family:system-ui,-apple-system,sans-serif;max-width:520px;margin:2rem auto;padding:0 1rem;color:#111;background:#fafafa}}
.card{{background:#fff;border:1px solid #e5e7eb;border-radius:12px;padding:1.25rem;box-shadow:0 1px 3px rgba(0,0,0,.05)}}
h1{{font-size:1.2rem;margin:0 0 .5rem}}
p{{font-size:.92rem;color:#4b5563;line-height:1.5}}
textarea{{width:100%;min-height:130px;box-sizing:border-box;padding:.75rem;border:1px solid #d1d5db;border-radius:8px;font-family:ui-monospace,monospace;font-size:.85rem}}
button{{margin-top:.75rem;width:100%;padding:.75rem;border:0;border-radius:8px;background:#111827;color:#fff;font-size:1rem;cursor:pointer}}
.err{{background:#fef2f2;color:#b91c1c;border:1px solid #fecaca;padding:.65rem;border-radius:8px;margin-bottom:.75rem;font-size:.9rem}}
.note{{margin-top:.75rem;font-size:.8rem;color:#6b7280}}
</style>
</head>
<body>
<div class="card">
<h1>{heading}</h1>
<p>{guide}</p>
{error_block}
<form method="post">
<textarea name="cookie" required placeholder="{placeholder}"></textarea>
<button type="submit">{submit}</button>
</form>
<p class="note">{note}</p>
</div>
</body>
</html>"#
    )
}

fn render_success_html(spec: &PlatformAuthSpec) -> String {
    let html_lang = mogu::current_locale().html_lang();
    let platform_name = spec.platform.display_name();
    let title = escape_html(&mogu::tf(
        "qr_bridge.success_title",
        &[("platform", platform_name)],
    ));
    let heading = escape_html(&mogu::tf(
        "qr_bridge.success_heading",
        &[("platform", platform_name)],
    ));
    let body = escape_html(mogu::t("qr_bridge.success_body"));
    format!(
        r#"<!doctype html>
<html lang="{html_lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<style>
body{{font-family:system-ui,-apple-system,sans-serif;max-width:460px;margin:3rem auto;padding:0 1rem;text-align:center;color:#111}}
.ok{{color:#047857;font-size:1.25rem;font-weight:600;margin-bottom:.5rem}}
</style>
</head>
<body>
<div class="ok">{heading}</div>
<p>{body}</p>
</body>
</html>"#
    )
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn generate_one_time_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn resolve_bind_addr(override_addr: Option<&str>) -> Result<SocketAddr> {
    match override_addr {
        Some(raw) => {
            if let Ok(addr) = raw.parse::<SocketAddr>() {
                return Ok(addr);
            }
            if let Ok(ip) = raw.parse::<IpAddr>() {
                return Ok(SocketAddr::new(ip, 0));
            }
            Err(Error::Config(mogu::tf(
                "qr_bridge.invalid_bind",
                &[("raw", raw)],
            )))
        }
        None => Ok(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)),
    }
}

fn advertise_ip(bound: IpAddr) -> IpAddr {
    if !bound.is_unspecified() {
        return bound;
    }
    detect_lan_ipv4()
        .map(IpAddr::V4)
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

/// Discovers the preferred outbound local IPv4 without sending network traffic.
fn detect_lan_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(8, 8, 8, 8), 80)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mogu::{PlatformId, platform_auth_spec};

    #[tokio::test]
    async fn bridge_rejects_bad_token_and_accepts_valid_cookie_once() {
        let spec = platform_auth_spec(PlatformId::Bilibili).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let token = generate_one_time_token();
        let token_clone = token.clone();

        let server = tokio::spawn(async move {
            serve_until_cookie(
                listener,
                spec,
                &token_clone,
                Duration::from_secs(5),
                Arc::new(|_: &CookieCredential| Ok(())),
            )
            .await
        });

        let mut bad = TcpStream::connect(addr).await.unwrap();
        bad.write_all(b"GET /auth/wrong HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut bad_resp = String::new();
        bad.read_to_string(&mut bad_resp).await.unwrap();
        assert!(bad_resp.starts_with("HTTP/1.1 404"));

        let mut get = TcpStream::connect(addr).await.unwrap();
        get.write_all(format!("GET /auth/{token} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut get_resp = String::new();
        get.read_to_string(&mut get_resp).await.unwrap();
        assert!(get_resp.starts_with("HTTP/1.1 200"));
        assert!(get_resp.contains("Cache-Control: no-store"));

        let body = "cookie=bili_jct%3Donly";
        let mut incomplete = TcpStream::connect(addr).await.unwrap();
        incomplete
            .write_all(
                format!(
                    "POST /auth/{token} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut inc_resp = String::new();
        incomplete.read_to_string(&mut inc_resp).await.unwrap();
        assert!(inc_resp.starts_with("HTTP/1.1 400"));

        let body = "cookie=SESSDATA%3Dsecret_val%3B%20bili_jct%3Dtok";
        let mut post = TcpStream::connect(addr).await.unwrap();
        post.write_all(
            format!(
                "POST /auth/{token} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let mut post_resp = String::new();
        post.read_to_string(&mut post_resp).await.unwrap();
        assert!(post_resp.starts_with("HTTP/1.1 200"));

        let credential = server.await.unwrap().unwrap();
        assert_eq!(credential.as_str(), "SESSDATA=secret_val; bili_jct=tok");
    }

    #[test]
    fn constant_time_comparison_checks_length_and_bytes() {
        assert!(constant_time_eq(b"abcdef", b"abcdef"));
        assert!(!constant_time_eq(b"abcdef", b"abcdeg"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }

    #[test]
    fn formats_ipv6_bridge_urls_with_brackets() {
        let ipv6 = format_bridge_url(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 8080, "tok");
        assert_eq!(ipv6, "http://[::1]:8080/auth/tok");
        let ipv4 = format_bridge_url(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080, "tok");
        assert_eq!(ipv4, "http://127.0.0.1:8080/auth/tok");
    }
}
