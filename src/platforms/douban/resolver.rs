use std::{fmt, time::Duration};

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, COOKIE, LOCATION, REFERER, USER_AGENT},
};
use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, ResolvedPost, Result,
    auth::{CookieCredential, CredentialStatus, assess_cookie_for_platform},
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
    parse::build_topic_post,
    share::{extract_topic_id, is_allowed_redirect_host, is_short_link},
};

const MOBILE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) \
    AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";
const MAX_JSON_BYTES: usize = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 6;

#[derive(Clone)]
pub struct DoubanResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    cookie: Option<CookieCredential>,
}

impl fmt::Debug for DoubanResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DoubanResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .finish_non_exhaustive()
    }
}

impl DoubanResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_cookie(cookie: impl Into<String>) -> Result<Self> {
        let cred = CookieCredential::new(cookie)
            .ok_or_else(|| crate::platforms::util::err_cookie_empty("DOUBAN_COOKIE"))?;
        Self::with_options(ResolverOptions::default().with_cookie(Some(cred)))
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(DEFAULT_RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Douban),
        )?;
        Ok(Self {
            client,
            timeout,
            proxy: options.proxy,
            cookie: options.cookie,
        })
    }

    pub fn credential_status(&self) -> CredentialStatus {
        assess_cookie_for_platform(
            PlatformId::Douban,
            self.cookie.as_ref().map(CookieCredential::as_str),
        )
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(url, &["douban.com", "douc.cc"])?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Douban),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let target = if is_short_link(url) {
            self.expand_short_link(url).await?
        } else {
            url.clone()
        };
        let topic_id = extract_topic_id(&target).ok_or(Error::UnsupportedUrl)?;
        let api_url = Url::parse(&format!(
            "https://m.douban.com/rexxar/api/v2/group/topic/{topic_id}"
        ))
        .map_err(|_| Error::UpstreamChanged)?;
        let mut request = self
            .client
            .get(api_url)
            .header(USER_AGENT, MOBILE_UA)
            .header(REFERER, "https://m.douban.com/")
            .header(ACCEPT, "application/json");
        if let Some(cookie) = &self.cookie {
            request = request.header(COOKIE, cookie.as_str());
        }
        let response = request.send().await.map_err(|error| {
            map_network_error(
                &error,
                &crate::platforms::util::err_request_timeout(crate::PlatformId::Douban),
                &crate::platforms::util::err_request_failed(crate::PlatformId::Douban),
            )
        })?;
        let status = response.status();
        let bytes = read_body_limited(response, MAX_JSON_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_read_timeout(crate::PlatformId::Douban),
                &crate::platforms::util::err_read_failed(crate::PlatformId::Douban),
            )
        })
        .await?;

        if !status.is_success() {
            return Err(classify_error(status, &bytes));
        }

        let payload: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
        build_topic_post(&topic_id, &payload)
    }

    async fn expand_short_link(&self, url: &Url) -> Result<Url> {
        let mut current = url.clone();
        for _ in 0..MAX_REDIRECTS {
            if !is_allowed_redirect_host(&current) {
                return Err(crate::platforms::util::err_short_url_redirect_disallowed(
                    crate::PlatformId::Douban,
                ));
            }
            let response = self
                .client
                .get(current.clone())
                .header(USER_AGENT, MOBILE_UA)
                .send()
                .await
                .map_err(|error| {
                    map_network_error(
                        &error,
                        &crate::platforms::util::err_short_url_request_timeout(
                            crate::PlatformId::Douban,
                        ),
                        &crate::platforms::util::err_short_url_request_failed(
                            crate::PlatformId::Douban,
                        ),
                    )
                })?;
            if !response.status().is_redirection() {
                if extract_topic_id(response.url()).is_some() {
                    return Ok(response.url().clone());
                }
                return Err(Error::UpstreamChanged);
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
            if extract_topic_id(&current).is_some() {
                return Ok(current);
            }
        }
        Err(crate::platforms::util::err_short_url_redirect_too_many(
            crate::PlatformId::Douban,
        ))
    }
}

fn classify_error(status: StatusCode, body: &[u8]) -> Error {
    if status == StatusCode::TOO_MANY_REQUESTS {
        return Error::RateLimited;
    }
    if status == StatusCode::NOT_FOUND || status == StatusCode::GONE {
        return Error::NotFound;
    }
    if let Ok(json) = serde_json::from_slice::<Value>(body) {
        let msg = json.get("msg").and_then(Value::as_str).unwrap_or_default();
        if msg == "need_permission"
            || status == StatusCode::UNAUTHORIZED
            || status == StatusCode::FORBIDDEN
        {
            return Error::LoginRequired;
        }
        if msg.contains("not_found") {
            return Error::NotFound;
        }
    }
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Error::LoginRequired;
    }
    crate::platforms::util::err_api_http(crate::PlatformId::Douban, status.as_u16())
}

impl PlatformResolver for DoubanResolver {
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
