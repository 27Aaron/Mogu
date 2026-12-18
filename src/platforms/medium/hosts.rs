//! Reviewed media hosts and download identity for Medium.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed media hosts; dot-prefixed entries match subdomains.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[".medium.com"];

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://medium.com".into()),
        referer: Some("https://medium.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
