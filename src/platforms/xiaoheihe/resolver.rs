use std::{
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use reqwest::{
    Client, StatusCode,
    header::{COOKIE, LOCATION, USER_AGENT},
};
use serde_json::Value;
use url::Url;

use crate::{
    Error, ResolvedPost, Result,
    platforms::{
        PlatformResolver, PlatformSpec,
        util::{
            DEFAULT_RESOLVE_TIMEOUT, ResolverOptions, map_network_error, read_body_limited,
            resolve_with_timeout, resolver_http_client_with_proxy,
        },
    },
};

use super::{
    SPEC, extract_share_url,
    hosts::USER_AGENT_VALUE,
    parse::parse_link_tree,
    share::{extract_link_id, is_allowed_xiaoheihe_host, is_api_redirect_host},
    sign::{fetch_shumei_did, sign_hkey},
};

const API_ENDPOINT: &str = "https://api.xiaoheihe.cn/bbs/app/link/tree";
const API_PATH: &str = "/bbs/app/link/tree";
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 6;

#[derive(Clone)]
pub struct XiaoheiheResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    cached_did: Arc<Mutex<Option<String>>>,
}

impl fmt::Debug for XiaoheiheResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("XiaoheiheResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .finish_non_exhaustive()
    }
}

impl XiaoheiheResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(DEFAULT_RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Xiaoheihe),
        )?;
        Ok(Self {
            client,
            timeout,
            proxy: options.proxy,
            cached_did: Arc::new(Mutex::new(None)),
        })
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(url, &["xiaoheihe.cn"])?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Xiaoheihe),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let target = if is_api_redirect_host(url) && extract_link_id(url).is_none() {
            self.expand_redirect(url).await?
        } else {
            url.clone()
        };
        let link_id = extract_link_id(&target).ok_or(Error::UnsupportedUrl)?;

        let did = self.device_token().await?;
        let sig = sign_hkey(API_PATH);

        let mut endpoint = Url::parse(API_ENDPOINT).map_err(|_| Error::UpstreamChanged)?;
        endpoint
            .query_pairs_mut()
            .append_pair("os_type", "web")
            .append_pair("app", "heybox")
            .append_pair("client_type", "web")
            .append_pair("version", "999.0.4")
            .append_pair("web_version", "2.5")
            .append_pair("x_client_type", "web")
            .append_pair("x_app", "heybox_website")
            .append_pair("heybox_id", "")
            .append_pair("x_os_type", "Windows")
            .append_pair("device_info", "Chrome")
            .append_pair("link_id", &link_id)
            .append_pair("owner_only", "1")
            .append_pair("hkey", &sig.hkey)
            .append_pair("_time", &sig.time)
            .append_pair("nonce", &sig.nonce);

        let cookie_header = reqwest::header::HeaderValue::from_str(&format!("x_xhh_tokenid={did}"))
            .map_err(|_| Error::UpstreamChanged)?;
        let response = self
            .client
            .get(endpoint)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .header(COOKIE, cookie_header)
            .send()
            .await
            .map_err(|error| {
                map_network_error(
                    &error,
                    &crate::platforms::util::err_request_timeout(crate::PlatformId::Xiaoheihe),
                    &crate::platforms::util::err_request_failed(crate::PlatformId::Xiaoheihe),
                )
            })?;
        match response.status() {
            StatusCode::TOO_MANY_REQUESTS => return Err(Error::RateLimited),
            StatusCode::NOT_FOUND | StatusCode::GONE => return Err(Error::NotFound),
            status if !status.is_success() => {
                return Err(crate::platforms::util::err_api_http(
                    crate::PlatformId::Xiaoheihe,
                    status.as_u16(),
                ));
            }
            _ => {}
        }
        let bytes = read_body_limited(response, MAX_JSON_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_read_timeout(crate::PlatformId::Xiaoheihe),
                &crate::platforms::util::err_read_failed(crate::PlatformId::Xiaoheihe),
            )
        })
        .await?;
        let payload: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
        match payload.get("status").and_then(Value::as_str) {
            Some("ok") => {
                let result = payload.get("result").ok_or(Error::UpstreamChanged)?;
                parse_link_tree(&link_id, result)
            }
            Some("login" | "relogin") => Err(Error::LoginRequired),
            Some("show_captcha") => Err(Error::RateLimited),
            Some("lack_token") => {
                // Evict stale device token so the next attempt refreshes it.
                *self
                    .cached_did
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                Err(Error::UpstreamChanged)
            }
            _ => Err(Error::UpstreamChanged),
        }
    }

    async fn device_token(&self) -> Result<String> {
        if let Some(existing) = self
            .cached_did
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            return Ok(existing);
        }
        let did = fetch_shumei_did(&self.client).await?;
        *self
            .cached_did
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(did.clone());
        Ok(did)
    }

    async fn expand_redirect(&self, url: &Url) -> Result<Url> {
        let mut current = url.clone();
        for _ in 0..MAX_REDIRECTS {
            if !is_allowed_xiaoheihe_host(&current) {
                return Err(crate::platforms::util::err_redirect_disallowed(
                    crate::PlatformId::Xiaoheihe,
                ));
            }
            let response = self
                .client
                .get(current.clone())
                .header(USER_AGENT, USER_AGENT_VALUE)
                .send()
                .await
                .map_err(|error| {
                    map_network_error(
                        &error,
                        &crate::platforms::util::err_short_url_request_timeout(
                            crate::PlatformId::Xiaoheihe,
                        ),
                        &crate::platforms::util::err_short_url_request_failed(
                            crate::PlatformId::Xiaoheihe,
                        ),
                    )
                })?;
            if !response.status().is_redirection() {
                return Ok(response.url().clone());
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(Error::UpstreamChanged)?;
            current = current.join(location).map_err(|_| Error::UpstreamChanged)?;
            if current.scheme() == "http" {
                let _ = current.set_scheme("https");
            }
            if !is_allowed_xiaoheihe_host(&current) {
                return Err(crate::platforms::util::err_redirect_disallowed(
                    crate::PlatformId::Xiaoheihe,
                ));
            }
            if extract_link_id(&current).is_some() {
                return Ok(current);
            }
        }
        Err(crate::platforms::util::err_redirect_too_many(
            crate::PlatformId::Xiaoheihe,
        ))
    }
}

impl PlatformResolver for XiaoheiheResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        Self::resolve_url(self, url).await
    }
}
