//! Reviewed media hosts and download identity for Bangumi.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed media hosts; dot-prefixed entries match subdomains.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[".bangumi.tv", ".bgm.tv", ".chii.in"];

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://bgm.tv".into()),
        referer: Some("https://bgm.tv/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
