//! Zuiyou platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, REVIEWED_ZUIYOU_MEDIA_HOSTS, download_identity};
pub use resolver::ZuiyouResolver;
pub use share::extract_share_url;

/// Static Zuiyou adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Zuiyou,
    "public share API (no login)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
