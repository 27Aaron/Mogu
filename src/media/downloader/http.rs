//! HTTP client pinning, response validation, and transient retries.

use std::{error::Error as StdError, future::Future, sync::Arc, time::Duration};

use reqwest::{
    Client, Proxy, Response, StatusCode,
    header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, HeaderMap},
    redirect::Policy,
};
use tracing::warn;
use url::Url;

use crate::{Error, Result};

use super::{
    CONNECT_TIMEOUT,
    ssrf::{PublicDnsResolver, SsrfDnsError},
};

pub(super) async fn retry_transient_downloads<T, F, Fut>(
    mut operation: F,
    retry_delays: &[Duration],
) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let max_attempts = retry_delays.len() + 1;
    for attempt in 1..=max_attempts {
        match operation().await {
            Ok(value) => return Ok(value),
            Err(error) if is_transient_download_error(&error) && attempt < max_attempts => {
                let delay = retry_delays[attempt - 1];
                warn!(
                    event = "media_download_retry",
                    attempt,
                    max_attempts,
                    ?delay,
                    error = %error,
                    "transient media download error, retrying"
                );
                tokio::time::sleep(delay).await;
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!("the download retry loop always returns on its final attempt")
}

pub(super) fn is_transient_download_error(error: &Error) -> bool {
    // Retry rate limits on the fixed transient schedule.
    matches!(error, Error::Network(_) | Error::RateLimited)
}

/// Builds a pooled HTTPS client whose DNS resolver enforces public-IP checks
/// on every connection, preserving HTTP keep-alive and TLS session reuse.
pub(super) fn pooled_public_http_client(
    request_timeout: Duration,
    read_timeout: Duration,
) -> Result<Client> {
    Client::builder()
        .redirect(Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(read_timeout)
        .timeout(request_timeout)
        .https_only(true)
        .no_proxy()
        .dns_resolver(Arc::new(PublicDnsResolver::new()))
        .build()
        .map_err(|_| Error::Config(crate::i18n::t("media.dl.http_client_init").to_owned()))
}

// Host allowlist, scheme validation, and local DNS public-IP checks (for
// socks4/socks5 local DNS) still run before every request hop.
pub(super) fn proxy_http_client(
    proxy: &Url,
    request_timeout: Duration,
    read_timeout: Duration,
) -> Result<Client> {
    if !matches!(
        proxy.scheme(),
        "http" | "https" | "socks4" | "socks5" | "socks5h"
    ) || proxy.host_str().is_none()
    {
        return Err(Error::Config(
            crate::i18n::t("media.dl.proxy_invalid").to_owned(),
        ));
    }
    let resolver = Arc::new(PublicDnsResolver::with_proxy_exempt(proxy));
    let proxy = Proxy::all(proxy.as_str())
        .map_err(|_| Error::Config(crate::i18n::t("media.dl.proxy_invalid").to_owned()))?;
    Client::builder()
        .redirect(Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(read_timeout)
        .timeout(request_timeout)
        .https_only(true)
        .dns_resolver(resolver)
        .proxy(proxy)
        .build()
        .map_err(|_| Error::Config(crate::i18n::t("media.dl.proxy_client_init").to_owned()))
}

pub(super) fn check_response_status(status: StatusCode) -> Result<()> {
    match status {
        StatusCode::OK => Ok(()),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::Expired),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
        StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_EARLY => {
            let code = status.as_u16().to_string();
            Err(Error::Network(crate::i18n::tf(
                "media.dl.http_temp_unavailable",
                &[("status", &code)],
            )))
        }
        status if status.is_server_error() => {
            let code = status.as_u16().to_string();
            Err(Error::Network(crate::i18n::tf(
                "media.dl.http_temp_unavailable",
                &[("status", &code)],
            )))
        }
        status => {
            let code = status.as_u16().to_string();
            Err(Error::Download(crate::i18n::tf(
                "media.dl.http_status",
                &[("status", &code)],
            )))
        }
    }
}

pub(super) fn checked_content_length(response: &Response) -> Result<Option<u64>> {
    let Some(raw) = response.headers().get(CONTENT_LENGTH) else {
        return Ok(None);
    };
    let raw = raw.to_str().map_err(|_| {
        Error::Download(crate::i18n::t("media.dl.content_length_invalid").to_owned())
    })?;
    let length = raw.parse::<u64>().map_err(|_| {
        Error::Download(crate::i18n::t("media.dl.content_length_invalid").to_owned())
    })?;
    Ok(Some(length))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ContentRange {
    pub(super) start: Option<u64>,
    pub(super) end: Option<u64>,
    pub(super) total: Option<u64>,
}

impl ContentRange {
    pub(super) fn response_length(self) -> Option<u64> {
        self.end?.checked_sub(self.start?)?.checked_add(1)
    }
}

/// Parses satisfied and unsatisfied byte `Content-Range` values.
pub(super) fn parse_content_range(headers: &HeaderMap) -> Option<ContentRange> {
    let raw = headers.get(CONTENT_RANGE)?.to_str().ok()?.trim();
    let (unit, value) = raw.split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (range, total) = value.trim().split_once('/')?;
    let total = match total.trim() {
        "*" => None,
        value => Some(value.parse::<u64>().ok()?),
    };

    if range.trim() == "*" {
        return total.map(|total| ContentRange {
            start: None,
            end: None,
            total: Some(total),
        });
    }

    let (start, end) = range.trim().split_once('-')?;
    let start = start.parse::<u64>().ok()?;
    let end = end.parse::<u64>().ok()?;
    if start > end
        || end.checked_sub(start)?.checked_add(1).is_none()
        || total.is_some_and(|total| end >= total)
    {
        return None;
    }
    Some(ContentRange {
        start: Some(start),
        end: Some(end),
        total,
    })
}

pub(super) fn reject_encoded_response(response: &Response) -> Result<()> {
    for value in response.headers().get_all(CONTENT_ENCODING) {
        let value = value.to_str().map_err(|_| {
            Error::Download(crate::i18n::t("media.dl.content_encoding_invalid").to_owned())
        })?;
        if !value.eq_ignore_ascii_case("identity") {
            return Err(Error::Download(
                crate::i18n::t("media.dl.identity_ignored").to_owned(),
            ));
        }
    }
    Ok(())
}

pub(super) fn extract_if_range_validator(headers: &HeaderMap) -> Option<String> {
    if let Some(etag) = strong_etag(headers) {
        return Some(etag.to_owned());
    }
    headers
        .get(reqwest::header::LAST_MODIFIED)?
        .to_str()
        .ok()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(super) fn strong_etag(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(reqwest::header::ETAG)?.to_str().ok()?.trim();
    if raw.is_empty() || raw.starts_with("W/") || raw.starts_with("w/") {
        return None;
    }
    Some(raw)
}

pub(super) fn map_reqwest_download_error(error: reqwest::Error) -> Error {
    let mut source = error.source();
    while let Some(err) = source {
        if let Some(dns) = err.downcast_ref::<SsrfDnsError>() {
            return dns.kind.into_error();
        }
        source = err.source();
    }
    if error.is_timeout() {
        Error::Network(crate::i18n::t("media.dl.request_timeout").to_owned())
    } else {
        Error::Network(crate::i18n::t("media.dl.network_failed").to_owned())
    }
}
