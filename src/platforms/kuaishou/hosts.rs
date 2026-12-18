//! Reviewed media hosts and download identity for Kuaishou.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed media hosts; dot-prefixed entries match subdomains.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[
    ".chenzhongtech.com",
    ".kuaishou.com",
    ".kwaicdn.com",
    ".kwimgs.com",
    ".yximgs.com",
];

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://www.kuaishou.com".into()),
        referer: Some("https://www.kuaishou.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
