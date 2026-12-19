use std::{fmt, time::Duration};

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, CONTENT_TYPE, COOKIE, LOCATION, REFERER, USER_AGENT},
};
use serde_json::{Value, json};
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
    hosts::USER_AGENT_VALUE,
    parse::{parse_graphql_post, parse_html_post},
    share::{extract_photo_id, is_allowed_kuaishou_host, is_short_link},
};

const GRAPHQL_URL: &str = "https://www.kuaishou.com/graphql";
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 8;

const VISION_VIDEO_DETAIL_QUERY: &str = "query visionVideoDetail($photoId: String, $type: String, $page: String, $webPageArea: String) { visionVideoDetail(photoId: $photoId, type: $type, page: $page, webPageArea: $webPageArea) { status type photo { id duration caption coverUrl photoUrl manifest { adaptationSet { duration representation { url backupUrl codecs height width avgBitrate } } } manifestH265 photoH265Url videoResource } } }";

#[derive(Clone)]
pub struct KuaishouResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    cookie: Option<CookieCredential>,
}

impl fmt::Debug for KuaishouResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KuaishouResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .finish_non_exhaustive()
    }
}

impl KuaishouResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_cookie(cookie: impl Into<String>) -> Result<Self> {
        let cred = CookieCredential::new(cookie)
            .ok_or_else(|| crate::platforms::util::err_cookie_empty("KUAISHOU_COOKIE"))?;
        Self::with_options(ResolverOptions::default().with_cookie(Some(cred)))
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(DEFAULT_RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Kuaishou),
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
            PlatformId::Kuaishou,
            self.cookie.as_ref().map(CookieCredential::as_str),
        )
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(
            url,
            &["kuaishou.com", "chenzhongtech.com"],
        )?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Kuaishou),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let resolved = if is_short_link(url) {
            self.expand_short_link(url).await?
        } else {
            url.clone()
        };
        let photo_id = extract_photo_id(&resolved).ok_or(Error::UnsupportedUrl)?;

        let mut candidates = vec![resolved.clone()];
        if let Ok(fw) = Url::parse(&format!(
            "https://v.m.chenzhongtech.com/fw/photo/{photo_id}"
        )) && fw != resolved
        {
            candidates.push(fw);
        }

        let mut last_error = Error::UpstreamChanged;
        for candidate in candidates {
            for ua in [USER_AGENT_VALUE, "Mozilla/5.0"] {
                match self.fetch_html(&candidate, ua).await {
                    Ok(html) => match parse_html_post(&photo_id, &html) {
                        Ok(post) => return Ok(post),
                        Err(Error::NotFound) => return Err(Error::NotFound),
                        Err(err) => last_error = err,
                    },
                    Err(err @ (Error::NotFound | Error::RateLimited)) => return Err(err),
                    Err(err) => last_error = err,
                }
            }
        }

        match self.fetch_graphql_video(&photo_id).await {
            Ok(post) => Ok(post),
            Err(err) => Err(if matches!(last_error, Error::UpstreamChanged) {
                err
            } else {
                last_error
            }),
        }
    }

    async fn expand_short_link(&self, url: &Url) -> Result<Url> {
        let mut current = url.clone();
        for _ in 0..MAX_REDIRECTS {
            if !is_allowed_kuaishou_host(&current) {
                return Err(crate::platforms::util::err_short_url_redirect_disallowed(
                    crate::PlatformId::Kuaishou,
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
                            crate::PlatformId::Kuaishou,
                        ),
                        &crate::platforms::util::err_short_url_request_failed(
                            crate::PlatformId::Kuaishou,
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
            if !is_allowed_kuaishou_host(&current) {
                return Err(crate::platforms::util::err_short_url_redirect_disallowed(
                    crate::PlatformId::Kuaishou,
                ));
            }
            if !is_short_link(&current) && extract_photo_id(&current).is_some() {
                return Ok(current);
            }
        }
        Err(crate::platforms::util::err_short_url_redirect_too_many(
            crate::PlatformId::Kuaishou,
        ))
    }

    async fn fetch_html(&self, url: &Url, ua: &str) -> Result<String> {
        let mut req = self
            .client
            .get(url.clone())
            .header(USER_AGENT, ua)
            .header(REFERER, "https://www.kuaishou.com/")
            .header(
                ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            );
        if let Some(cookie) = &self.cookie
            && is_kuaishou_cookie_host(url)
        {
            req = req.header(COOKIE, cookie.as_str());
        }
        let response = req.send().await.map_err(|error| {
            map_network_error(
                &error,
                &crate::platforms::util::err_page_request_timeout(crate::PlatformId::Kuaishou),
                &crate::platforms::util::err_page_request_failed(crate::PlatformId::Kuaishou),
            )
        })?;
        match response.status() {
            StatusCode::NOT_FOUND | StatusCode::GONE => return Err(Error::NotFound),
            StatusCode::TOO_MANY_REQUESTS => return Err(Error::RateLimited),
            status if !status.is_success() => {
                return Err(crate::platforms::util::err_page_http(
                    crate::PlatformId::Kuaishou,
                    status.as_u16(),
                ));
            }
            _ => {}
        }
        let bytes = read_body_limited(response, MAX_BODY_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_page_read_timeout(crate::PlatformId::Kuaishou),
                &crate::platforms::util::err_page_read_failed(crate::PlatformId::Kuaishou),
            )
        })
        .await?;
        String::from_utf8(bytes).map_err(|_| Error::UpstreamChanged)
    }

    async fn fetch_graphql_video(&self, photo_id: &str) -> Result<ResolvedPost> {
        let body = json!({
            "operationName": "visionVideoDetail",
            "variables": { "photoId": photo_id, "page": "search" },
            "query": VISION_VIDEO_DETAIL_QUERY,
        });
        let mut req = self
            .client
            .post(GRAPHQL_URL)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .header(REFERER, "https://www.kuaishou.com/")
            .header(CONTENT_TYPE, "application/json")
            .json(&body);
        if let Some(cookie) = &self.cookie {
            req = req.header(COOKIE, cookie.as_str());
        }
        let response = req.send().await.map_err(|error| {
            map_network_error(
                &error,
                &crate::platforms::util::err_graphql_request_timeout(crate::PlatformId::Kuaishou),
                &crate::platforms::util::err_graphql_request_failed(crate::PlatformId::Kuaishou),
            )
        })?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            return Err(Error::RateLimited);
        }
        if !response.status().is_success() {
            return Err(crate::platforms::util::err_graphql_http(
                crate::PlatformId::Kuaishou,
                response.status().as_u16(),
            ));
        }
        let bytes = read_body_limited(response, MAX_BODY_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_graphql_read_timeout(crate::PlatformId::Kuaishou),
                &crate::platforms::util::err_graphql_read_failed(crate::PlatformId::Kuaishou),
            )
        })
        .await?;
        let payload: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
        parse_graphql_post(photo_id, &payload)
    }
}

impl PlatformResolver for KuaishouResolver {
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

fn is_kuaishou_cookie_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str().is_some_and(|host| {
            let h = host.to_ascii_lowercase();
            h == "kuaishou.com" || h.ends_with(".kuaishou.com")
        })
}
