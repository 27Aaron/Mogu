//! WeChat Official Account article platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, REVIEWED_WECHAT_ARTICLE_MEDIA_HOSTS, download_identity};
pub use resolver::WechatArticleResolver;
pub use share::extract_share_url;

/// Static WeChat Official Account article registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::WechatArticle,
    "public article page (no login)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
