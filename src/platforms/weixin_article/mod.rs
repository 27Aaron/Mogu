//! Weixin Official Account article platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, REVIEWED_WEIXIN_ARTICLE_MEDIA_HOSTS, download_identity};
pub use resolver::WeixinArticleResolver;
pub use share::extract_share_url;

/// Static Weixin Official Account article registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::WeixinArticle,
    "platform.capability.weixin_article",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
