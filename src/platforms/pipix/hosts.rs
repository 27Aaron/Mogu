//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed exact-match media hosts. Covers the current Pipix image and video
/// CDNs plus the legacy ByteDance hosts still present in older posts.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[
    "p3-ppx-sign.byteimg.com",
    "p3-ppx.byteimg.com",
    "p3.pstatp.com",
    "p6-ppx-sign.byteimg.com",
    "p9-ppx-sign.byteimg.com",
    "p9-ppx.byteimg.com",
    "p9.pstatp.com",
    "v26-cdn-tos.ppxvod.com",
    "v3-cdn-tos.ppxvod.com",
    "v3-ppx.ixigua.com",
];

pub const REVIEWED_PIPIX_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://h5.pipix.com".into()),
        referer: Some("https://h5.pipix.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
