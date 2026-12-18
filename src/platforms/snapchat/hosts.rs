//! Reviewed media hosts and download identity for Snapchat.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed media hosts; dot-prefixed entries match subdomains.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[".sc-cdn.net", ".snapchat.com"];

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://www.snapchat.com".into()),
        referer: Some("https://www.snapchat.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
