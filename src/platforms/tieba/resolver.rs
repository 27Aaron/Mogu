//! Network orchestration for public Tieba threads.

use std::time::Duration;

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, CONTENT_TYPE, USER_AGENT},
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
    SPEC,
    hosts::USER_AGENT_VALUE,
    parse::build_post,
    share::{NormalizedShareUrl, extract_share_url, normalize_share_url},
    sign::{FormFields, sign, thread_fields},
};

const RESOLVE_TIMEOUT: Duration = DEFAULT_RESOLVE_TIMEOUT;
// Upstream redirects the HTTPS form of this fixed endpoint to plain HTTP, so
// fetch the HTTP origin directly. No user data is sent.
const TBS_URL: &str = "http://tieba.baidu.com/dc/common/tbs";
const THREAD_URL: &str = "https://tieba.baidu.com/c/f/pb/page_pc";
const MAX_TBS_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub struct TiebaResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
}

impl std::fmt::Debug for TiebaResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TiebaResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .finish_non_exhaustive()
    }
}

impl TiebaResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Tieba),
        )?;
        Ok(Self {
            client,
            timeout,
            proxy: options.proxy,
        })
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        let normalized = normalize_share_url(url)?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(normalized),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Tieba),
        )
        .await
    }

    async fn resolve_normalized(&self, normalized: NormalizedShareUrl) -> Result<ResolvedPost> {
        let tbs = self.fetch_tbs().await?;
        let fields = signed_fields(&normalized.post_id, &tbs);
        let body = form_body(&fields);
        let response = self
            .client
            .post(THREAD_URL)
            .header(ACCEPT, "application/json, text/plain, */*")
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(USER_AGENT, USER_AGENT_VALUE)
            .body(body)
            .send()
            .await
            .map_err(|error| {
                map_network_error(
                    &error,
                    &crate::platforms::util::err_request_timeout(crate::PlatformId::Tieba),
                    &crate::platforms::util::err_connect_failed(crate::PlatformId::Tieba),
                )
            })?;

        map_status(response.status())?;
        let bytes = read_body_limited(response, MAX_RESPONSE_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_request_timeout(crate::PlatformId::Tieba),
                &crate::platforms::util::err_connect_failed(crate::PlatformId::Tieba),
            )
        })
        .await?;
        build_post(&bytes, normalized.canonical_url, normalized.post_id)
    }

    async fn fetch_tbs(&self) -> Result<String> {
        let response = self
            .client
            .get(TBS_URL)
            .header(ACCEPT, "application/json, text/plain, */*")
            .header(USER_AGENT, USER_AGENT_VALUE)
            .send()
            .await
            .map_err(|error| {
                map_network_error(
                    &error,
                    &crate::platforms::util::err_request_timeout(crate::PlatformId::Tieba),
                    &crate::platforms::util::err_connect_failed(crate::PlatformId::Tieba),
                )
            })?;

        map_status(response.status())?;
        let bytes = read_body_limited(response, MAX_TBS_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_request_timeout(crate::PlatformId::Tieba),
                &crate::platforms::util::err_connect_failed(crate::PlatformId::Tieba),
            )
        })
        .await?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
        parse_tbs(&value)
    }
}

impl PlatformResolver for TiebaResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        TiebaResolver::resolve_url(self, url).await
    }
}

fn signed_fields(post_id: &str, tbs: &str) -> FormFields {
    let mut fields = thread_fields(post_id, tbs);
    let signature = sign(&fields);
    fields.insert("sign", signature);
    fields
}

fn form_body(fields: &FormFields) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields.iter())
        .finish()
}

fn parse_tbs(value: &Value) -> Result<String> {
    let tbs = match value.get("tbs") {
        Some(Value::String(tbs)) => tbs.trim().to_owned(),
        Some(Value::Number(tbs)) => tbs.to_string(),
        _ => return Err(Error::UpstreamChanged),
    };
    if tbs.is_empty() {
        return Err(Error::UpstreamChanged);
    }
    Ok(tbs)
}

pub(super) fn map_status(status: StatusCode) -> Result<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        status if status.is_redirection() => Err(Error::UpstreamChanged),
        status => Err(crate::platforms::util::err_upstream_http(status.as_u16())),
    }
}
