//! Zhihu QA, Zhuanlan articles, Pins, and Daily stories platform adapter.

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
pub use resolver::ZhihuResolver;
pub use share::extract_share_url;

/// Static Zhihu adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Zhihu,
    "QA answers, Zhuanlan articles, Pins, and Daily (requires ZHIHU_COOKIE with d_c0)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
