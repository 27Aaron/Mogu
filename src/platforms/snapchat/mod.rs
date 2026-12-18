//! Snapchat spotlight and user video platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::SnapchatResolver;
pub use share::extract_share_url;

/// Static Snapchat adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Snapchat,
    "public spotlight and user videos via yt-dlp",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
