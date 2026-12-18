//! Douban group topic platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::DoubanResolver;
pub use share::extract_share_url;

/// Static Douban adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Douban,
    "group topics (video, images, animations, and Markdown text; optional cookie)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
