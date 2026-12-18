//! Bangumi subject topics, group topics, and blogs adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::BangumiResolver;
pub use share::extract_share_url;

/// Static Bangumi adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Bangumi,
    "subject/group topics and blogs with BBCode-to-Markdown conversion (no login)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
