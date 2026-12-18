mod hosts;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_MEDIA_HOSTS, download_identity};
pub use resolver::YouTubeResolver;
pub use share::extract_share_url;

pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Youtube,
    "videos, shorts, and YouTube Music via yt-dlp (optional cookie)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
