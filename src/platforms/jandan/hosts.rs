//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed media hosts. Current posts serve body images from the reviewed
/// `img.wangmoyu.com` CDN; relative images resolve to `jandan.net`, and legacy
/// posts use `*.jandan.net` image subdomains.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[".jandan.net", "img.wangmoyu.com", "jandan.net"];

pub const REVIEWED_JANDAN_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://jandan.net".into()),
        referer: Some("https://jandan.net/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
