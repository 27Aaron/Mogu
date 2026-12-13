//! Weibo platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;
mod visitor;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, REVIEWED_WEIBO_MEDIA_HOSTS, download_identity};
pub use resolver::WeiboResolver;
pub use share::extract_share_url;

/// Static Weibo adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Weibo,
    "public post (anonymous access)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
