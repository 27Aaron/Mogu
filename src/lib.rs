pub mod config;
pub mod cookie;
pub mod download;
pub mod error;
pub mod http;
pub mod model;
pub mod platforms;
pub mod url;

use std::sync::Arc;

use platforms::PlatformRegistry;

pub use download::{DownloadOptions, DownloadResult, DownloadedFile, Progress};
pub use error::{Error, Result};
pub use model::{MediaItem, MediaKind, PlatformId, Post, PostKind};
pub use platforms::{ParseRequest, Platform, PlatformInfo};

pub struct Prism {
    registry: PlatformRegistry,
}

impl Prism {
    pub fn new() -> Self {
        Self {
            registry: PlatformRegistry::new(),
        }
    }

    pub fn platforms(&self) -> Vec<PlatformInfo> {
        self.registry.infos()
    }

    pub fn platform(&self, id: PlatformId) -> Option<Arc<dyn Platform>> {
        self.registry.by_id(id)
    }

    /// Detect which platform handles the given share text or URL.
    pub fn detect_platform(&self, input: &str) -> Option<PlatformId> {
        self.registry
            .find(input)
            .ok()
            .map(|(platform, _)| platform.id())
    }

    pub async fn parse(&self, input: &str, request: &ParseRequest) -> Result<Post> {
        let (platform, url) = self.registry.find(input)?;
        platform.resolve(url, request).await
    }

    pub async fn download(
        &self,
        input: &str,
        parse_request: &ParseRequest,
        options: &DownloadOptions,
        progress: Option<Arc<dyn Progress>>,
    ) -> Result<DownloadResult> {
        let (platform, url) = self.registry.find(input)?;
        let post = platform.resolve(url, parse_request).await?;
        download::download_post(&post, platform, options, progress).await
    }
}

impl Default for Prism {
    fn default() -> Self {
        Self::new()
    }
}
