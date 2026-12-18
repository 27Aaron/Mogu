//! Kuaishou video and photo atlas platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::KuaishouResolver;
pub use share::extract_share_url;

/// Static Kuaishou adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Kuaishou,
    "short videos and photo atlases (HTML state + GraphQL fallback; optional cookie)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
