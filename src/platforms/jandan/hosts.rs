//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

pub(super) const USER_AGENT_VALUE: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/// Reviewed media hosts. Current posts serve body images from the reviewed
/// `img.wangmoyu.com` CDN; relative images resolve to `jandan.net`, and legacy
/// posts use `*.jandan.net` image subdomains.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &["img.wangmoyu.com", "jandan.net", ".jandan.net"];

pub const REVIEWED_JANDAN_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://jandan.net".into()),
        referer: Some("https://jandan.net/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
