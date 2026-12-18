//! Reviewed media hosts and anti-hotlink download identity for Douban.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed media hosts; dot-prefixed entries match subdomains.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[".douban.com", ".doubanio.com"];

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://www.douban.com".into()),
        referer: Some("https://www.douban.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
