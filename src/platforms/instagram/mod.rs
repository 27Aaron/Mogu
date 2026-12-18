//! Instagram posts, reels, and carousels platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::InstagramResolver;
pub use share::extract_share_url;

/// Static Instagram adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Instagram,
    "posts, reels, and carousels (browser TLS + multi-stage & yt-dlp fallback; optional cookie)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
