pub mod api;
pub mod link;
pub mod parse;

use async_trait::async_trait;
use url::Url;

use crate::{
    error::{Error, Result},
    http::{DownloadIdentity, api_client},
    model::{PlatformId, Post},
    platforms::{ParseRequest, Platform},
};

#[derive(Debug, Default)]
pub struct DouyinPlatform;

impl DouyinPlatform {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Platform for DouyinPlatform {
    fn id(&self) -> PlatformId {
        PlatformId::Douyin
    }

    fn display_name(&self) -> &'static str {
        "抖音"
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
        let target = api::resolve_target(&client, target, request.cookie.clone()).await?;
        let html = api::fetch_share_page(&client, &target, request.cookie.clone()).await?;
        match target {
            link::DouyinRef::Aweme { id, .. } => parse::parse_share_page(&html, &id),
            link::DouyinRef::Short { .. } => Err(Error::UpstreamChanged),
        }
    }

    fn download_identity(&self) -> DownloadIdentity {
        DownloadIdentity {
            origin: Some("https://www.douyin.com".into()),
            referer: Some("https://www.douyin.com/".into()),
            user_agent: crate::http::BROWSER_USER_AGENT.to_owned(),
        }
    }

    fn is_media_host(&self, host: &str) -> bool {
        parse::is_reviewed_media_host(host)
    }
}
