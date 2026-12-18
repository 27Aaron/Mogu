//! Xiaoheihe (Heybox) video, image, GIF, and article platform adapter.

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
pub use resolver::XiaoheiheResolver;
pub use share::extract_share_url;

/// Static Xiaoheihe adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Xiaoheihe,
    "videos, image sets, GIFs, and Markdown articles with pure-Rust hkey & device signing",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
