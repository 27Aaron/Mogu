//! Twitter / X tweets, media, and long-form Articles platform adapter.

mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::TwitterResolver;
pub use share::extract_share_url;

/// Static Twitter / X adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Twitter,
    "tweets, videos, GIFs, Note Tweets, and X Articles (optional cookie for gated tweets)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
