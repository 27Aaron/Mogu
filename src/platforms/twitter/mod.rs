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

pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Twitter,
    "platform.capability.twitter",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
