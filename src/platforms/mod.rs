pub mod bilibili;
pub mod douyin;
pub mod twitter;
pub mod wechat_channels;
pub mod weibo;

use std::sync::Arc;
use url::Url;

use crate::{
    error::Result,
    http::DownloadIdentity,
    model::{PlatformId, Post},
    url as u,
};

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

#[async_trait::async_trait]
pub trait Platform: Send + Sync {
    fn id(&self) -> PlatformId;
    fn display_name(&self) -> &'static str;
    fn supported_types(&self) -> &'static [&'static str];
    fn extract_url(&self, input: &str) -> Result<Url>;
    async fn resolve(&self, url: Url, request: &ParseRequest) -> Result<Post>;
    fn download_identity(&self) -> DownloadIdentity;
    fn is_media_host(&self, host: &str) -> bool;
}

macro_rules! impl_platform {
    ($ty:ty, $id:expr, $types:expr, $site:expr, $resolve:expr) => {
        impl $ty {
            pub fn new() -> Self {
                Self::default()
            }
        }
        #[async_trait::async_trait]
        impl crate::platforms::Platform for $ty {
            fn id(&self) -> crate::model::PlatformId {
                $id
            }
            fn display_name(&self) -> &'static str {
                $id.display_name()
            }
            fn supported_types(&self) -> &'static [&'static str] {
                $types
            }
            fn extract_url(&self, i: &str) -> crate::error::Result<url::Url> {
                extract(i)
            }
            fn download_identity(&self) -> crate::http::DownloadIdentity {
                crate::http::DownloadIdentity::site($site)
            }
            fn is_media_host(&self, h: &str) -> bool {
                is_reviewed_media_host(h)
            }
            async fn resolve(
                &self,
                u: url::Url,
                r: &crate::platforms::ParseRequest,
            ) -> crate::error::Result<crate::model::Post> {
                $resolve(self, u, r).await
            }
        }
    };
}
pub(crate) use impl_platform;

pub struct PlatformRegistry {
    platforms: [Arc<dyn Platform>; 5],
}

fn hint(host: &str) -> Option<PlatformId> {
    let b = host.as_bytes();
    let n = b.len();
    if n < 5 {
        return None;
    }
    let lc = |k: usize| b[n - k].to_ascii_lowercase();
    match (lc(1), lc(5), lc(4)) {
        (b'm', b'i', _) | (b'n', _, b'3') | (b'v', _, _) => Some(PlatformId::Bilibili),
        (b'm', b'n', _) => Some(PlatformId::Douyin),
        (b'm', b'x' | b'r', _) => Some(PlatformId::Twitter),
        (b'm', b'o', _) | (b'n', _, b'o') => Some(PlatformId::Weibo),
        (b'm', b'q', b'.') => Some(PlatformId::WechatChannels),
        _ => None,
    }
}

impl PlatformRegistry {
    pub fn new() -> Self {
        Self {
            platforms: [
                Arc::new(bilibili::BilibiliPlatform::new()),
                Arc::new(douyin::DouyinPlatform::new()),
                Arc::new(twitter::TwitterPlatform::new()),
                Arc::new(weibo::WeiboPlatform::new()),
                Arc::new(wechat_channels::WechatChannelsPlatform::new()),
            ],
        }
    }
    pub fn detect(&self, input: &str) -> Option<PlatformId> {
        let (mut had, mut found) = (false, None);
        u::scan_url_candidates(input, |slice, sch| {
            had = true;
            let (a, p, q) = u::split_candidate(slice, sch);
            let clean =
                !a.is_empty() && !a.ends_with('.') && !a.bytes().any(|b| b"@:[".contains(&b));
            found = if clean {
                hint(a).filter(|id| match id {
                    PlatformId::Bilibili => bilibili::valid_parts(a, p),
                    PlatformId::Douyin => douyin::valid_parts(a, p, q),
                    PlatformId::Twitter => twitter::valid_parts(a, p),
                    PlatformId::Weibo => weibo::valid_parts(a, p, q),
                    PlatformId::WechatChannels => wechat_channels::valid_parts(a, p, q),
                })
            } else {
                self.match_candidate(slice, sch).ok().map(|(p, _)| p.id())
            };
            found.is_none()
        });
        found.or_else(|| (!had && bilibili::has_bare_bvid(input)).then_some(PlatformId::Bilibili))
    }
    pub fn find(&self, input: &str) -> Result<(Arc<dyn Platform>, Url)> {
        let (mut had, mut found) = (false, None);
        u::scan_url_candidates(input, |s, sch| {
            had = true;
            found = self.match_candidate(s, sch).ok();
            found.is_none()
        });
        let bare = || {
            (!had)
                .then(|| bilibili::extract_bare_bvid_url(input))
                .flatten()
        };
        found
            .or_else(|| bare().map(|u| (Arc::clone(&self.platforms[0]), u)))
            .ok_or_else(|| u::unsupported_preview(input))
    }
    #[cold]
    fn match_candidate(&self, slice: &str, sch: bool) -> Result<(Arc<dyn Platform>, Url)> {
        let err = || u::unsupported_preview(slice);
        let h = u::split_candidate(slice, sch)
            .0
            .split(':')
            .next()
            .unwrap_or("")
            .trim_end_matches('.');
        let id = hint(h).ok_or_else(err)?;
        let url = u::parse_candidate_url(slice, sch).ok_or_else(err)?;
        let canon = match id {
            PlatformId::Bilibili => bilibili::normalize(&url)
                .ok()
                .map(bilibili::BilibiliRef::into_url),
            PlatformId::Douyin => douyin::normalize(&url)
                .ok()
                .map(douyin::DouyinRef::into_url),
            PlatformId::Twitter => twitter::normalize(&url).ok().map(|t| t.url),
            PlatformId::Weibo => weibo::normalize(&url).ok().map(weibo::WeiboRef::into_url),
            PlatformId::WechatChannels => wechat_channels::normalize(&url)
                .ok()
                .map(wechat_channels::WechatChannelsRef::into_url),
        };
        canon
            .map(|u| (Arc::clone(&self.platforms[id.index()]), u))
            .ok_or_else(err)
    }
    pub fn by_id(&self, id: PlatformId) -> Option<Arc<dyn Platform>> {
        Some(Arc::clone(&self.platforms[id.index()]))
    }
    pub fn infos(&self) -> Vec<PlatformInfo> {
        let mk = |p: &Arc<dyn Platform>| PlatformInfo {
            id: p.id(),
            name: p.display_name(),
            supported_types: p.supported_types(),
        };
        self.platforms.iter().map(mk).collect()
    }
}

impl Default for PlatformRegistry {
    fn default() -> Self {
        Self::new()
    }
}
