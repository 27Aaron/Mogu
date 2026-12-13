//! Toutiao platform adapter.

mod hosts;
mod nesting;
mod parse;
mod resolver;
mod share;
mod vod;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, REVIEWED_TOUTIAO_MEDIA_HOSTS, download_identity};
pub use resolver::ToutiaoResolver;
pub use share::extract_share_url;

/// Static Toutiao adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Toutiao,
    "public page (no login)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
