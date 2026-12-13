//! Tieba platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;
mod sign;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, REVIEWED_TIEBA_MEDIA_HOSTS, download_identity};
pub use resolver::TiebaResolver;
pub use share::extract_share_url;

/// Static Tieba adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Tieba,
    "public thread page (no login)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
