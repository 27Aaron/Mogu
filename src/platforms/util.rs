//! Common helpers shared by platform adapters: resolver HTTP plumbing and
//! small text and URL normalizers.

use std::{fmt, future::Future, time::Duration};

use md5::{Digest, Md5};
use reqwest::{Client, Proxy, redirect::Policy};
use url::Url;

use crate::{
    Error, PlatformId, Result,
    auth::CookieCredential,
    i18n,
    media::{YtDlpInfo, host::is_reviewed_https_url},
    model::{MediaSource, MediaSourceKind, ResolvedPost},
};

pub const DEFAULT_RESOLVE_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default desktop browser User-Agent shared by web-facing platform adapters.
pub(crate) const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

#[derive(Clone, Default)]
pub struct ResolverOptions {
    pub proxy: Option<Url>,
    pub cookie: Option<CookieCredential>,
    pub timeout: Option<Duration>,
}

impl ResolverOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_proxy(mut self, proxy: Option<Url>) -> Self {
        self.proxy = proxy;
        self
    }

    pub fn with_cookie(mut self, cookie: Option<CookieCredential>) -> Self {
        self.cookie = cookie;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

impl fmt::Debug for ResolverOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolverOptions")
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// Accepts `http`, `https`, `socks4`, `socks5`, and `socks5h` proxy URLs with a host.
pub fn validate_proxy_url(raw: &str) -> Result<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::Config(i18n::t("platform.err.proxy_empty").into()));
    }
    let url = Url::parse(trimmed)
        .map_err(|_| Error::Config(i18n::t("platform.err.proxy_invalid_format").into()))?;
    if !matches!(
        url.scheme(),
        "http" | "https" | "socks5" | "socks5h" | "socks4"
    ) || url.host_str().is_none()
    {
        return Err(Error::Config(
            i18n::t("platform.err.proxy_invalid_scheme").into(),
        ));
    }
    Ok(url)
}

/// Builds a resolver client with automatic redirects disabled.
pub fn resolver_http_client_with_proxy(
    timeout: Duration,
    proxy: Option<&Url>,
    config_error: &str,
) -> Result<Client> {
    let mut builder = Client::builder()
        .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
        .timeout(timeout)
        .redirect(Policy::none());
    if let Some(proxy_url) = proxy {
        let proxy = Proxy::all(proxy_url.as_str())
            .map_err(|_| Error::Config(i18n::t("platform.err.proxy_invalid_format").to_owned()))?;
        builder = builder.proxy(proxy);
    } else {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|_| Error::Config(config_error.to_owned()))
}

pub(crate) fn err_http_init(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.http_init",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_tls_init(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.tls_init",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_resolve_timeout(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.resolve_timeout",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_request_timeout(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.request_timeout",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_request_failed(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.request_failed",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_connect_failed(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.connect_failed",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_read_timeout(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.read_timeout",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_read_failed(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.read_failed",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_page_request_timeout(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.page_request_timeout",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_page_request_failed(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.page_request_failed",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_page_read_timeout(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.page_read_timeout",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_page_read_failed(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.page_read_failed",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_graphql_request_timeout(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.graphql_request_timeout",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_graphql_request_failed(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.graphql_request_failed",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_graphql_read_timeout(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.graphql_read_timeout",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_graphql_read_failed(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.graphql_read_failed",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_short_url_request_timeout(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.short_url_request_timeout",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_short_url_request_failed(platform: PlatformId) -> String {
    i18n::tf(
        "platform.err.short_url_request_failed",
        &[("platform", platform.display_name())],
    )
}

pub(crate) fn err_api_http(platform: PlatformId, status: u16) -> Error {
    let status = status.to_string();
    Error::Network(i18n::tf(
        "platform.err.api_http",
        &[("platform", platform.display_name()), ("status", &status)],
    ))
}

pub(crate) fn err_page_http(platform: PlatformId, status: u16) -> Error {
    let status = status.to_string();
    Error::Network(i18n::tf(
        "platform.err.page_http",
        &[("platform", platform.display_name()), ("status", &status)],
    ))
}

pub(crate) fn err_graphql_http(platform: PlatformId, status: u16) -> Error {
    let status = status.to_string();
    Error::Network(i18n::tf(
        "platform.err.graphql_http",
        &[("platform", platform.display_name()), ("status", &status)],
    ))
}

pub(crate) fn err_upstream_http(status: u16) -> Error {
    let status = status.to_string();
    Error::Network(i18n::tf(
        "platform.err.upstream_http",
        &[("status", &status)],
    ))
}

pub(crate) fn err_cookie_empty(env_var: &str) -> Error {
    Error::Config(i18n::tf(
        "platform.err.cookie_empty",
        &[("env_var", env_var)],
    ))
}

pub(crate) fn err_redirect_disallowed(platform: PlatformId) -> Error {
    Error::Network(i18n::tf(
        "platform.err.redirect_disallowed",
        &[("platform", platform.display_name())],
    ))
}

pub(crate) fn err_redirect_too_many(platform: PlatformId) -> Error {
    Error::Network(i18n::tf(
        "platform.err.redirect_too_many",
        &[("platform", platform.display_name())],
    ))
}

pub(crate) fn err_short_url_redirect_disallowed(platform: PlatformId) -> Error {
    Error::Network(i18n::tf(
        "platform.err.short_url_redirect_disallowed",
        &[("platform", platform.display_name())],
    ))
}

pub(crate) fn err_short_url_redirect_too_many(platform: PlatformId) -> Error {
    Error::Network(i18n::tf(
        "platform.err.short_url_redirect_too_many",
        &[("platform", platform.display_name())],
    ))
}

/// Wraps a resolver future with a wall-clock timeout.
pub async fn resolve_with_timeout<T>(
    timeout: Duration,
    future: impl Future<Output = Result<T>>,
    timeout_message: &str,
) -> Result<T> {
    tokio::time::timeout(timeout, future)
        .await
        .map_err(|_| Error::Network(timeout_message.to_owned()))?
}

/// Maps request failures without exposing signed URLs.
pub fn map_network_error(error: &reqwest::Error, timeout_msg: &str, fail_msg: &str) -> Error {
    if error.is_timeout() {
        Error::Network(timeout_msg.into())
    } else {
        Error::Network(fail_msg.into())
    }
}

pub async fn read_body_limited(
    mut response: reqwest::Response,
    max_bytes: usize,
    map_error: impl Fn(&reqwest::Error) -> Error,
) -> Result<Vec<u8>> {
    let content_length = response.content_length();
    if content_length.is_some_and(|length| length > max_bytes as u64) {
        return Err(Error::UpstreamChanged);
    }

    // Preallocate only from a bounded Content-Length.
    let initial_capacity = content_length
        .and_then(|length| usize::try_from(length).ok())
        .filter(|length| *length <= max_bytes)
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_capacity);
    while let Some(chunk) = response.chunk().await.map_err(|error| map_error(&error))? {
        bytes
            .len()
            .checked_add(chunk.len())
            .filter(|length| *length <= max_bytes)
            .ok_or(Error::UpstreamChanged)?;
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Maximum DOM nesting depth allowed before recursive HTML-to-Markdown
/// conversion (`htmd` recurses once per level on tokio's 2 MiB worker stack).
pub(crate) const MAX_HTML_DEPTH: usize = 64;
/// Maximum DOM node count allowed before HTML-to-Markdown conversion.
pub(crate) const MAX_HTML_NODES: usize = 200_000;

/// Rejects an HTML subtree that nests too deep or has too many nodes.
/// Uses an explicit stack so it survives the exact inputs it rejects.
pub(crate) fn ensure_html_bounded(
    root: ego_tree::NodeRef<'_, scraper::Node>,
    max_depth: usize,
    max_nodes: usize,
) -> Result<()> {
    let mut pending = vec![(root, 0usize)];
    let mut nodes = 0usize;
    while let Some((node, depth)) = pending.pop() {
        nodes += 1;
        if depth > max_depth || nodes > max_nodes {
            return Err(Error::UpstreamChanged);
        }
        for child in node.children() {
            pending.push((child, depth + 1));
        }
    }
    Ok(())
}

/// Converts an untrusted HTML fragment to Markdown after checking DOM bounds.
pub(crate) fn convert_html_bounded(html: &str) -> Result<String> {
    let document = scraper::Html::parse_fragment(html);
    ensure_html_bounded(document.tree.root(), MAX_HTML_DEPTH, MAX_HTML_NODES)?;
    Ok(htmd::convert(html).unwrap_or_else(|_| html.to_owned()))
}

/// Collapses excess blank lines while preserving Markdown block structure.
pub(crate) fn normalize_markdown(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len());
    let mut blank_lines = 0;
    for line in raw.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank_lines += 1;
            if blank_lines > 1 {
                continue;
            }
        } else {
            blank_lines = 0;
        }
        if !normalized.is_empty() {
            normalized.push('\n');
        }
        normalized.push_str(line);
    }
    normalized.trim().to_owned()
}

/// Collapses runs of whitespace into single spaces, or returns `None` when nothing is left.
pub(crate) fn normalize_whitespace(raw: &str) -> Option<String> {
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!normalized.is_empty()).then_some(normalized)
}

/// Verifies that `url`'s own host matches one of `allowed_suffixes` (exact or
/// subdomain) so `resolve_url(&Url)` cannot scrape an embedded platform URL out
/// of an unrelated host's query string.
pub(crate) fn ensure_direct_url_host(url: &Url, allowed_suffixes: &[&str]) -> Result<()> {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::UnsupportedUrl);
    }
    let host = url
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or(Error::UnsupportedUrl)?;
    let matched = allowed_suffixes.iter().any(|suffix| {
        host == *suffix
            || host
                .strip_suffix(suffix)
                .is_some_and(|prefix| prefix.ends_with('.'))
    });
    if matched {
        Ok(())
    } else {
        Err(Error::UnsupportedUrl)
    }
}

/// Prefixes `https://` unless the candidate already carries an HTTP(S) scheme.
pub(crate) fn with_default_scheme(candidate: &str) -> String {
    if candidate
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
        || candidate
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
    {
        candidate.to_owned()
    } else {
        format!("https://{candidate}")
    }
}

/// Rejects a schemeless host match that is embedded inside a larger token or URL path.
pub(crate) fn is_embedded_match(input: &str, start: usize) -> bool {
    input[..start]
        .chars()
        .next_back()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | '/'))
}

/// Rejects an identifier immediately followed by more identifier characters.
pub(crate) fn has_identifier_suffix(input: &str, end: usize) -> bool {
    input[end..]
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
}

/// Encodes raw bytes as lowercase hexadecimal.
pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Returns the lowercase hexadecimal MD5 digest of `data`.
pub(crate) fn md5_hex(data: &[u8]) -> String {
    hex_lower(&Md5::digest(data))
}

/// Parses an HTTP(S) or protocol-relative media URL, upgrades HTTP to HTTPS,
/// and verifies it against `allowed_hosts`.
pub(crate) fn parse_reviewed_https(raw: &str, allowed_hosts: &[&str]) -> Option<Url> {
    let trimmed = raw.trim();
    let mut url = if let Some(rest) = trimmed.strip_prefix("//") {
        Url::parse(&format!("https://{rest}")).ok()?
    } else {
        Url::parse(trimmed).ok()?
    };
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    is_reviewed_https_url(&url, allowed_hosts).then_some(url)
}

/// Resolves relative, protocol-relative, or plain-HTTP media URLs (optionally
/// against `base`), upgrades HTTP, strips fragments, enforces port 443, and
/// checks `allowed_hosts`. Only the host is logged on rejection.
pub(crate) fn resolve_reviewed_media_url(
    raw: &str,
    base: Option<&Url>,
    max_len: usize,
    allowed_hosts: &[&str],
    platform: PlatformId,
) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > max_len {
        return None;
    }
    if raw
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
        || raw
            .get(..11)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("javascript:"))
    {
        return None;
    }

    let mut url = match base {
        Some(base) => base.join(raw).ok()?,
        None => {
            if let Some(rest) = raw.strip_prefix("//") {
                Url::parse(&format!("https://{rest}")).ok()?
            } else {
                Url::parse(raw).ok()?
            }
        }
    };
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    url.set_fragment(None);
    if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
        return None;
    }
    if !is_reviewed_https_url(&url, allowed_hosts) {
        if let Some(host) = url.host_str() {
            tracing::debug!(
                platform = platform.as_str(),
                host,
                "skipping unreviewed media host"
            );
        }
        return None;
    }
    Some(url)
}

/// Builds a `ResolvedPost` backed by an external `yt-dlp` download source.
pub(crate) fn build_ytdlp_post(
    platform: PlatformId,
    post_id: String,
    canonical_url: Url,
    info: YtDlpInfo,
    reviewed_hosts: &[&str],
    allow_audio_only: bool,
    live_error_key: &'static str,
) -> Result<ResolvedPost> {
    if info.is_live {
        return Err(Error::UnsupportedContent(i18n::t(live_error_key).into()));
    }
    let cover_url = info
        .thumbnail_url
        .filter(|url| is_reviewed_https_url(url, reviewed_hosts));
    let source = MediaSource::new(canonical_url.clone())
        .with_provenance(MediaSourceKind::External)
        .with_codec(info.codec)
        .with_dimensions(info.width, info.height)
        .with_size_hint(info.size_hint)
        .with_duration_secs(info.duration_secs)
        .with_thumb_url(cover_url.clone());
    let mut post = if allow_audio_only && info.is_audio_only {
        ResolvedPost::new_audio(
            platform,
            post_id,
            canonical_url,
            info.title,
            cover_url,
            source,
        )
    } else {
        ResolvedPost::new_video(
            platform,
            post_id,
            canonical_url,
            info.title,
            cover_url,
            source,
            Vec::new(),
        )
    };
    post.content = info.description;
    Ok(post)
}
