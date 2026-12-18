//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed media hosts; dot-prefixed entries match subdomains.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[
    ".bilivideo.cn",
    ".bilivideo.com",
    ".bstarstatic.com",
    ".hdslb.com",
    "upos-hz-mirrorakam.akamaized.net",
    "upos-sz-estgcos.bilivideo.com",
    "upos-sz-mirrorali.bilivideo.com",
    "upos-sz-mirrorcos.bilivideo.com",
    "upos-sz-mirrorhw.bilivideo.com",
];

pub const REVIEWED_BILIBILI_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://www.bilibili.com".into()),
        referer: Some("https://www.bilibili.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
