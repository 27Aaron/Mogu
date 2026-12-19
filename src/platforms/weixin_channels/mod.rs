//! Weixin Channels platform adapter and media helpers.

mod api;
mod decrypt;
mod hosts;
mod login;
mod parse;
mod resolver;
mod share;

#[cfg(test)]
mod tests;

use super::PlatformSpec;
use crate::PlatformId;

pub use decrypt::decrypt_file_prefix;
pub use hosts::{REVIEWED_MEDIA_HOSTS, REVIEWED_WEIXIN_CHANNELS_MEDIA_HOSTS, download_identity};
pub use login::{
    QrLoginSession, QrPollStatus, poll_web_qr_login, start_web_qr_login,
    start_web_qr_login_with_proxy, wait_web_qr_login,
};
pub use resolver::{WeixinChannelsCredentialStatus, WeixinChannelsResolver, assess_yuanbao_cookie};
pub use share::{derive_direct_media_url, extract_share_url};

/// Static Weixin Channels adapter registration.
pub const SPEC: PlatformSpec = PlatformSpec::new(
    PlatformId::WeixinChannels,
    "needs YUANBAO_COOKIE (mogu weixin login)",
    extract_share_url,
    REVIEWED_MEDIA_HOSTS,
    download_identity,
    Some(decrypt::decrypt_prefix_owned),
);
