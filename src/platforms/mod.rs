pub mod bilibili;
pub mod douyin;
pub mod twitter;
pub mod weibo;

use std::sync::Arc;

use async_trait::async_trait;
use url::Url;

use crate::{
    error::{Error, Result},
    http::DownloadIdentity,
    model::{PlatformId, Post},
};

/// Per-request parse settings (proxy and optional Cookie header).
#[derive(Debug, Clone, Default)]
pub struct ParseRequest {
    pub proxy: Option<String>,
    pub cookie: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PlatformInfo {
    pub id: PlatformId,
    pub name: &'static str,
    pub supported_types: &'static [&'static str],
}

#[async_trait]
pub trait Platform: Send + Sync {
    fn id(&self) -> PlatformId;
    fn display_name(&self) -> &'static str;
    fn supported_types(&self) -> &'static [&'static str];

    /// Extract and validate a platform URL from a share text or URL.
    fn extract_url(&self, input: &str) -> Result<Url>;

    /// Resolve a previously extracted URL into a normalized post.
    async fn resolve(&self, url: Url, request: &ParseRequest) -> Result<Post>;

    /// Request identity used when downloading this platform's media.
    fn download_identity(&self) -> DownloadIdentity;

    /// Whether a media host is reviewed and allowed for downloads.
    fn is_media_host(&self, host: &str) -> bool;
}

pub struct PlatformRegistry {
    platforms: Vec<Arc<dyn Platform>>,
}

impl PlatformRegistry {
    pub fn new() -> Self {
        let bilibili: Arc<dyn Platform> = Arc::new(bilibili::BilibiliPlatform::new());
        let douyin: Arc<dyn Platform> = Arc::new(douyin::DouyinPlatform::new());
        let twitter: Arc<dyn Platform> = Arc::new(twitter::TwitterPlatform::new());
        let weibo: Arc<dyn Platform> = Arc::new(weibo::WeiboPlatform::new());
        Self {
            platforms: vec![bilibili, douyin, twitter, weibo],
        }
    }

    pub fn find(&self, input: &str) -> Result<(Arc<dyn Platform>, Url)> {
        for platform in &self.platforms {
            match platform.extract_url(input) {
                Ok(url) => return Ok((Arc::clone(platform), url)),
                Err(Error::UnsupportedUrl(_)) => continue,
                Err(error) => return Err(error),
            }
        }
        let preview: String = input.trim().chars().take(60).collect();
        Err(Error::UnsupportedUrl(preview))
    }

    pub fn by_id(&self, id: PlatformId) -> Option<Arc<dyn Platform>> {
        self.platforms
            .iter()
            .find(|platform| platform.id() == id)
            .map(Arc::clone)
    }

    pub fn infos(&self) -> Vec<PlatformInfo> {
        self.platforms
            .iter()
            .map(|platform| PlatformInfo {
                id: platform.id(),
                name: platform.display_name(),
                supported_types: platform.supported_types(),
            })
            .collect()
    }
}

impl Default for PlatformRegistry {
    fn default() -> Self {
        Self::new()
    }
}
