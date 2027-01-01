pub mod auth;
pub mod config;
pub mod cookie;
pub mod download;
pub mod error;
pub mod http;
mod json;
pub mod model;
pub mod platforms;
pub mod url;

use std::sync::Arc;

use ::url::Url;

pub use download::{DownloadOptions, DownloadResult, DownloadedFile, Progress};
pub use error::{Error, Result};
pub use model::{MediaItem, MediaKind, PlatformId, Post, PostKind};
pub use platforms::{ParseRequest, Platform, PlatformInfo};

#[derive(Default)]
pub struct Prism {
    registry: platforms::PlatformRegistry,
}

impl Prism {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn platforms(&self) -> Vec<PlatformInfo> {
        self.registry.infos()
    }
    pub fn platform(&self, id: PlatformId) -> Option<Arc<dyn Platform>> {
        self.registry.by_id(id)
    }
    pub fn detect_platform(&self, input: &str) -> Option<PlatformId> {
        self.registry.detect(input)
    }
    pub fn resolve_url(&self, input: &str) -> Result<(Arc<dyn Platform>, Url)> {
        self.registry.find(input)
    }
    pub async fn parse(&self, input: &str, req: &ParseRequest) -> Result<Post> {
        let (p, url) = self.registry.find(input)?;
        p.resolve(url, req).await
    }
    pub async fn download(
        &self,
        input: &str,
        req: &ParseRequest,
        opts: &DownloadOptions,
        prog: Option<Arc<dyn Progress>>,
    ) -> Result<DownloadResult> {
        let (p, url) = self.registry.find(input)?;
        download::download_post(&p.resolve(url, req).await?, p, opts, prog).await
    }
}
