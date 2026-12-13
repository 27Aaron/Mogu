//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

/// Reviewed exact-match media hosts.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[
    "finder.video.qq.com",
    "finder.video.wechat.com",
    "findermp.video.qq.com",
    "findermp.video.wechat.com",
];

pub const REVIEWED_WEIXIN_CHANNELS_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

const CHANNELS_ORIGIN: &str = "https://channels.weixin.qq.com";
const CHANNELS_REFERER: &str = "https://channels.weixin.qq.com/";
const MEDIA_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/// Desktop browser identity for the Yuanbao and Weixin JSON APIs.
///
/// Kept adapter-local rather than sharing `DESKTOP_USER_AGENT`: this adapter
/// sends Chrome 148 in both this header and `SEC_CH_UA_VALUE`, and changing
/// what upstream sees is a behavior change of its own.
pub(super) const USER_AGENT_VALUE: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/148.0.0.0 Safari/537.36";

/// Client hint paired with `USER_AGENT_VALUE`.
pub(super) const SEC_CH_UA_VALUE: &str =
    r#""Chromium";v="148", "Google Chrome";v="148", "Not/A)Brand";v="99""#;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some(CHANNELS_ORIGIN.to_owned()),
        referer: Some(CHANNELS_REFERER.to_owned()),
        user_agent: Some(MEDIA_USER_AGENT.to_owned()),
    }
}
