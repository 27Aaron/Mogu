//! Reviewed media hosts and download identity for Xiaoheihe.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed media hosts; dot-prefixed entries match subdomains.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[".heybox.cn", ".max-c.com", ".xiaoheihe.cn"];

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://www.xiaoheihe.cn".into()),
        referer: Some("https://www.xiaoheihe.cn/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
