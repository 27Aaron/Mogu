pub mod api;
mod constants;
pub mod link;
pub mod parse;

use async_trait::async_trait;
use url::Url;

use crate::{
    error::Result,
    http::{DownloadIdentity, api_client},
    model::{PlatformId, Post},
    platforms::{ParseRequest, Platform},
};

#[derive(Debug, Default)]
pub struct TwitterPlatform;

impl TwitterPlatform {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Platform for TwitterPlatform {
    fn id(&self) -> PlatformId {
        PlatformId::Twitter
    }

    fn display_name(&self) -> &'static str {
        "Twitter"
    }

    fn supported_types(&self) -> &'static [&'static str] {
        &["视频", "图文"]
    }

    fn extract_url(&self, input: &str) -> Result<Url> {
        link::extract(input)
    }

    async fn resolve(&self, url: Url, request: &ParseRequest) -> Result<Post> {
        let target = link::normalize(&url)?;
        let client = api_client(request.proxy.clone())?;
        let payload = api::fetch_tweet(&client, &target.id, request.cookie.clone()).await?;
        parse::parse_tweet(&payload, &target.url, &target.id)
    }

    fn download_identity(&self) -> DownloadIdentity {
        DownloadIdentity {
            origin: Some("https://x.com".into()),
            referer: Some("https://x.com/".into()),
            user_agent: crate::http::BROWSER_USER_AGENT.to_owned(),
        }
    }

    fn is_media_host(&self, host: &str) -> bool {
        parse::is_reviewed_media_host(host)
    }
}
