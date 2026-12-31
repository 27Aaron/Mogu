pub mod api;
pub mod link;
pub mod parse;

use async_trait::async_trait;
use url::Url;

use crate::{
    error::{Error, Result},
    http::{DownloadIdentity, api_client},
    model::{PlatformId, Post},
};

use crate::platforms::{ParseRequest, Platform};

use self::link::WeiboRef;

#[derive(Debug, Default)]
pub struct WeiboPlatform;

impl WeiboPlatform {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Platform for WeiboPlatform {
    fn id(&self) -> PlatformId {
        PlatformId::Weibo
    }

    fn display_name(&self) -> &'static str {
        "微博"
    }

    fn supported_types(&self) -> &'static [&'static str] {
        &["视频", "图文"]
    }

    fn extract_url(&self, input: &str) -> Result<Url> {
        link::extract(input)
    }

    async fn resolve(&self, url: Url, request: &ParseRequest) -> Result<Post> {
        let client = api_client(request.proxy.clone())?;
        let mut target = link::normalize(&url)?;
        if let WeiboRef::Short { url } = target {
            target = api::expand_short(&client, url).await?;
        }

        let auth = api::WeiboAuth::new(request.cookie.clone());
        match target {
            WeiboRef::Status { id, url } => {
                let payload = auth.fetch_status(&client, &id).await?;
                parse::parse_status(&payload, &url, &id)
            }
            WeiboRef::Tv { oid, url } => {
                let payload = auth.fetch_tv(&client, &oid).await?;
                parse::parse_tv(&payload, &url, &oid)
            }
            WeiboRef::Short { .. } => Err(Error::UpstreamChanged),
        }
    }

    fn download_identity(&self) -> DownloadIdentity {
        DownloadIdentity {
            origin: Some("https://weibo.com".into()),
            referer: Some("https://weibo.com/".into()),
            user_agent: crate::http::BROWSER_USER_AGENT.to_owned(),
        }
    }

    fn is_media_host(&self, host: &str) -> bool {
        parse::is_reviewed_media_host(host)
    }
}
