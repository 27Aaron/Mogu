//! Network orchestration for public Toutiao content.

use std::time::Duration;

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, LOCATION, REFERER, USER_AGENT},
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
    url::strip_fragment,
};

use super::{
    SPEC,
    hosts::USER_AGENT_VALUE,
    parse::{
        MediaDescriptor, article_descriptors, build_article_post, build_micro_post,
        build_video_post, image_item, video_item,
    },
    share::{ShareTarget, extract_share_url, is_page_host, normalize_share_url},
    vod,
};

const RESOLVE_TIMEOUT: Duration = DEFAULT_RESOLVE_TIMEOUT;
const INFO_API: &str = "https://m.toutiao.com/i";
const PAGE_REFERER: &str = "https://www.toutiao.com/";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

#[derive(Clone)]
pub struct ToutiaoResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
}

impl std::fmt::Debug for ToutiaoResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ToutiaoResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .finish_non_exhaustive()
    }
}

impl ToutiaoResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Toutiao),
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
        let target = normalize_share_url(url)?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(target),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Toutiao),
        )
        .await
    }

    async fn resolve_normalized(&self, target: ShareTarget) -> Result<ResolvedPost> {
        match target {
            ShareTarget::Content { id, canonical_url } => {
                self.resolve_content(&id, canonical_url).await
            }
            ShareTarget::Short { url } => {
                let target = self.expand_short(url).await?;
                Box::pin(self.resolve_normalized(target)).await
            }
        }
    }

    async fn resolve_content(&self, id: &str, canonical_url: Url) -> Result<ResolvedPost> {
        let payload = self.fetch_info(id).await?;
        let response: Value =
            serde_json::from_slice(&payload).map_err(|_| Error::UpstreamChanged)?;
        let data = response
            .get("data")
            .filter(|data| !data.is_null())
            .ok_or(Error::NotFound)?;

        if is_micro_post(data) {
            return build_micro_post(data, id.to_owned());
        }
        // "图文" is a verbatim upstream value; do not translate it or the
        // article route stops matching live payloads.
        if data.get("biz_tag").and_then(Value::as_str) == Some("图文") {
            return self.build_article(data, canonical_url, id).await;
        }
        if data
            .get("play_auth_token_v2")
            .and_then(Value::as_str)
            .is_some_and(|token| !token.is_empty())
        {
            let token = data
                .get("play_auth_token_v2")
                .and_then(Value::as_str)
                .ok_or(Error::UpstreamChanged)?;
            let play_info = vod::fetch_best_play_info(&self.client, token).await?;
            return build_video_post(data, &play_info, id.to_owned());
        }
        self.build_article(data, canonical_url, id).await
    }

    pub(super) async fn build_article(
        &self,
        data: &Value,
        canonical_url: Url,
        id: &str,
    ) -> Result<ResolvedPost> {
        let html = data.get("content").and_then(Value::as_str).unwrap_or("");
        let (descriptors, content) = article_descriptors(html, &canonical_url)?;
        let mut media = Vec::with_capacity(descriptors.len());
        let mut first_video_error = None;
        let mut videos_rate_limited = false;
        for descriptor in descriptors {
            match descriptor {
                MediaDescriptor::Image { url, width, height } => {
                    media.push(image_item(url, width, height));
                }
                MediaDescriptor::Video { token } => {
                    // Upstream asked to back off, so the remaining videos are
                    // not requested either. Images and text are still kept.
                    if videos_rate_limited {
                        continue;
                    }
                    match vod::fetch_best_play_info(&self.client, &token).await {
                        Ok(play_info) => media.push(video_item(&play_info)),
                        Err(error) => {
                            // One dead embed must not sink the text and the
                            // images around it. Only the typed error is logged:
                            // the token and the play URLs are credentials.
                            tracing::warn!(
                                error = %error,
                                "skipping an unavailable Toutiao article video"
                            );
                            videos_rate_limited = matches!(error, Error::RateLimited);
                            first_video_error.get_or_insert(error);
                        }
                    }
                }
            }
        }
        if media.is_empty()
            && let Some(error) = first_video_error
        {
            // Every embedded video failed and no other media remains.
            return Err(error);
        }
        build_article_post(data, media, content, id.to_owned())
    }

    async fn fetch_info(&self, id: &str) -> Result<Vec<u8>> {
        let url =
            Url::parse(&format!("{INFO_API}{id}/info/v2/")).map_err(|_| Error::UpstreamChanged)?;
        let response = self
            .client
            .get(url)
            .header(ACCEPT, "application/json, text/plain, */*")
            .header(REFERER, PAGE_REFERER)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .send()
            .await
            .map_err(|error| {
                map_network_error(
                    &error,
                    &crate::platforms::util::err_request_timeout(crate::PlatformId::Toutiao),
                    &crate::platforms::util::err_connect_failed(crate::PlatformId::Toutiao),
                )
            })?;
        map_status(response.status())?;
        read_body_limited(response, MAX_RESPONSE_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_request_timeout(crate::PlatformId::Toutiao),
                &crate::platforms::util::err_connect_failed(crate::PlatformId::Toutiao),
            )
        })
        .await
    }

    async fn expand_short(&self, start: Url) -> Result<ShareTarget> {
        let mut current = start;
        for redirects in 0..=MAX_REDIRECTS {
            let response = self
                .client
                .get(current.clone())
                .header(
                    ACCEPT,
                    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                )
                .header(REFERER, PAGE_REFERER)
                .header(USER_AGENT, USER_AGENT_VALUE)
                .send()
                .await
                .map_err(|error| {
                    map_network_error(
                        &error,
                        &crate::platforms::util::err_request_timeout(crate::PlatformId::Toutiao),
                        &crate::platforms::util::err_connect_failed(crate::PlatformId::Toutiao),
                    )
                })?;

            if response.status().is_redirection() {
                if redirects == MAX_REDIRECTS {
                    return Err(Error::UpstreamChanged);
                }
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or(Error::UpstreamChanged)?;
                let next = current.join(location).map_err(|_| Error::UpstreamChanged)?;
                current = validate_redirect(next)?;
                if let Ok(target) = short_link_target(&current) {
                    return Ok(target);
                }
                continue;
            }

            map_status(response.status())?;
            return short_link_target(&current);
        }
        Err(Error::UpstreamChanged)
    }
}

/// True for micro-post payloads, which carry a `thread` object. An explicit
/// `null` is an article-shaped payload, not a micro post.
pub(super) fn is_micro_post(data: &Value) -> bool {
    data.get("thread").is_some_and(Value::is_object)
}

/// Maps the page a short link finally lands on. A reviewed page host without
/// a content path means the link expired or points at content this adapter
/// does not support; neither is an upstream API change.
pub(super) fn short_link_target(url: &Url) -> Result<ShareTarget> {
    match normalize_share_url(url) {
        Ok(target @ ShareTarget::Content { .. }) => Ok(target),
        _ => Err(Error::UnsupportedUrl),
    }
}

impl PlatformResolver for ToutiaoResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        ToutiaoResolver::resolve_url(self, url).await
    }
}

/// Redirects may only stay on the reviewed Toutiao page hosts.
pub(super) fn validate_redirect(mut url: Url) -> Result<Url> {
    if url.scheme() == "http" {
        url.set_scheme("https")
            .map_err(|_| Error::UpstreamChanged)?;
    }
    if !is_page_host(&url) {
        return Err(Error::UpstreamChanged);
    }
    Ok(strip_fragment(&url))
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
