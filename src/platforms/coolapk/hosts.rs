//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed exact-match media hosts. Public post images are served from
/// `image.coolapk.com`; sibling Coolapk hosts are not allowlisted.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &["image.coolapk.com"];

pub const REVIEWED_COOLAPK_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://www.coolapk.com".into()),
        referer: Some("https://www.coolapk.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
