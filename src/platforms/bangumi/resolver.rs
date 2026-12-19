use std::{fmt, time::Duration};

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, USER_AGENT},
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
    parse::{build_blog_post, build_topic_post},
    share::{BangumiKind, parse_target},
};

const API_BASE: &str = "https://next.bgm.tv/p1";
const MAX_JSON_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone)]
pub struct BangumiResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
}

impl fmt::Debug for BangumiResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BangumiResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .finish_non_exhaustive()
    }
}

impl BangumiResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(DEFAULT_RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Bangumi),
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
        crate::platforms::util::ensure_direct_url_host(url, &["bgm.tv", "bangumi.tv", "chii.in"])?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Bangumi),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let target = parse_target(url)?;
        match target.kind {
            BangumiKind::Blog => {
                let blog_url = Url::parse(&format!("{API_BASE}/blogs/{}", target.id))
                    .map_err(|_| Error::UpstreamChanged)?;
                let photos_url =
                    Url::parse(&format!("{API_BASE}/blogs/{}/photos?limit=100", target.id))
                        .map_err(|_| Error::UpstreamChanged)?;
                let (blog, photos) =
                    tokio::join!(self.fetch_json(blog_url), self.fetch_json(photos_url),);
                let blog = blog?;
                build_blog_post(&target, &blog, photos.ok().as_ref())
            }
            BangumiKind::SubjectTopic | BangumiKind::GroupTopic => {
                let kind_seg = match target.kind {
                    BangumiKind::SubjectTopic => "subjects",
                    BangumiKind::GroupTopic => "groups",
                    BangumiKind::Blog => unreachable!(),
                };
                let topic_url =
                    Url::parse(&format!("{API_BASE}/{kind_seg}/-/topics/{}", target.id))
                        .map_err(|_| Error::UpstreamChanged)?;
                let topic = self.fetch_json(topic_url).await?;
                build_topic_post(&target, &topic)
            }
        }
    }

    async fn fetch_json(&self, url: Url) -> Result<Value> {
        let response = self
            .client
            .get(url)
            .header(ACCEPT, "application/json")
            .header(USER_AGENT, USER_AGENT_VALUE)
            .send()
            .await
            .map_err(|error| {
                map_network_error(
                    &error,
                    &crate::platforms::util::err_request_timeout(crate::PlatformId::Bangumi),
                    &crate::platforms::util::err_request_failed(crate::PlatformId::Bangumi),
                )
            })?;
        match response.status() {
            StatusCode::NOT_FOUND | StatusCode::GONE => return Err(Error::NotFound),
            StatusCode::TOO_MANY_REQUESTS => return Err(Error::RateLimited),
            status if !status.is_success() => {
                return Err(crate::platforms::util::err_api_http(
                    crate::PlatformId::Bangumi,
                    status.as_u16(),
                ));
            }
            _ => {}
        }
        let bytes = read_body_limited(response, MAX_JSON_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_read_timeout(crate::PlatformId::Bangumi),
                &crate::platforms::util::err_read_failed(crate::PlatformId::Bangumi),
            )
        })
        .await?;
        serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)
    }
}

impl PlatformResolver for BangumiResolver {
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
