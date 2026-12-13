//! Coolapk platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_COOLAPK_MEDIA_HOSTS, REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::CoolapkResolver;
pub use share::extract_share_url;

/// Static Coolapk adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Coolapk,
    "public web page (some posts need shareKey)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
