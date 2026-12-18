//! Xiaohongshu (RedNote) notes, videos, images, and Live Photos platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;
mod sign;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::XhsResolver;
pub use share::extract_share_url;

/// Static Xiaohongshu adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Xhs,
    "notes, videos, watermark-free images, and Live Photos (PC/H5/guest fallback; optional cookie)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
