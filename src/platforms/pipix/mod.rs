//! Pipix platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, REVIEWED_PIPIX_MEDIA_HOSTS, download_identity};
pub use resolver::PipixResolver;
pub use share::extract_share_url;

/// Static Pipix adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Pipix,
    "platform.capability.pipix",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
