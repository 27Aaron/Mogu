//! Reviewed media hosts and download identity for Instagram.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed media hosts; dot-prefixed entries match subdomains.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[".cdninstagram.com", ".fbcdn.net", ".instagram.com"];

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://www.instagram.com".into()),
        referer: Some("https://www.instagram.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
