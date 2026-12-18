//! Medium article platform adapter (GraphQL + Markdown paragraph renderer).

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::MediumResolver;
pub use share::extract_share_url;

/// Static Medium adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Medium,
    "articles with Markdown conversion and images (browser TLS emulation; no login)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
