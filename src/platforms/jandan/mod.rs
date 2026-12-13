//! Jandan platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_JANDAN_MEDIA_HOSTS, REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::JandanResolver;
pub use share::extract_share_url;

/// Static Jandan adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Jandan,
    "public article page (no login)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
