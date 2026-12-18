use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[
    ".ibytedtos.com",
    ".tiktok.com",
    ".tiktokcdn-eu.com",
    ".tiktokcdn-us.com",
    ".tiktokcdn.com",
    ".tiktokv.com",
];

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://www.tiktok.com".into()),
        referer: Some("https://www.tiktok.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
