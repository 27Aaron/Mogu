//! Bilibili platform adapter.

mod hosts;
mod login;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use hosts::{REVIEWED_BILIBILI_MEDIA_HOSTS, REVIEWED_MEDIA_HOSTS, download_identity};
pub use login::{
    QrLoginSession, QrPollStatus, poll_web_qr_login, poll_web_qr_login_with_proxy,
    start_web_qr_login, start_web_qr_login_with_proxy, wait_web_qr_login,
    wait_web_qr_login_with_proxy,
};
pub use resolver::BilibiliResolver;
pub use share::extract_share_url;

/// Static Bilibili adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::Bilibili,
    "video, dynamic/opus, audio, and international bilibili.tv (QR login unlocks higher quality)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    None,
);
