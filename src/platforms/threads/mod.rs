//! Threads (Meta) posts, images, and videos platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::ThreadsResolver;
pub use share::extract_share_url;

/// Static Threads adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Threads,
    "public posts, images, carousels, and videos (optional cookie for gated posts)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
