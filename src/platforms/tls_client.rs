//! Browser-emulated HTTPS client powered by `wreq` for metadata extraction.
//!
//! Direct media downloads continue through `MediaDownloader`; this module is
//! strictly for platform metadata endpoints that enforce browser TLS/HTTP2
//! fingerprints (such as Cloudflare-fronted GraphQL APIs).

use std::time::Duration;

use futures_util::StreamExt;
use url::Url;
use wreq::{Client, Proxy, Response, redirect};
use wreq_util::Emulation;

use crate::{Error, Result};

/// Builds a Chrome-emulated HTTPS-only `wreq::Client` with optional proxy and cookie store.
pub(crate) fn browser_tls_client(
    timeout: Duration,
    proxy: Option<&Url>,
    enable_cookie_store: bool,
    init_err_msg: &str,
) -> Result<Client> {
    let mut builder = Client::builder()
        .emulation(Emulation::Chrome136)
        .redirect(redirect::Policy::none())
        .https_only(true)
        .timeout(timeout)
        .cookie_store(enable_cookie_store);
    if let Some(proxy_url) = proxy {
        let parsed =
            Proxy::all(proxy_url.as_str()).map_err(|_| Error::Config("代理位址無效".into()))?;
        builder = builder.proxy(parsed);
    }
    builder
        .build()
        .map_err(|_| Error::Config(init_err_msg.to_owned()))
}

/// Streams a `wreq::Response` body up to `max_bytes` so hostile responses stay bounded.
pub(crate) async fn read_wreq_body_limited(
    response: Response,
    max_bytes: usize,
    timeout_msg: &str,
    network_msg: &str,
) -> Result<Vec<u8>> {
    if let Some(len) = response.content_length()
        && len > max_bytes as u64
    {
        return Err(Error::UpstreamChanged);
    }
    let mut buf = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(item) = stream.next().await {
        let chunk = item.map_err(|err| {
            if err.is_timeout() {
                Error::Network(timeout_msg.to_owned())
            } else {
                Error::Network(network_msg.to_owned())
            }
        })?;
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(Error::UpstreamChanged);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}
