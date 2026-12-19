use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[
    ".ggpht.com",
    ".googlevideo.com",
    ".ytimg.com",
    "lh3.googleusercontent.com",
    "yt3.googleusercontent.com",
];

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://www.youtube.com".into()),
        referer: Some("https://www.youtube.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
