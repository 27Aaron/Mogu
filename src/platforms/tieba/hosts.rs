//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

pub(super) const USER_AGENT_VALUE: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/// Reviewed exact-match media hosts. Thread images are served from the Baidu
/// image hosts; videos use the Tieba transcode CDN. Sibling hosts are not
/// allowlisted.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[
    "hiphotos.baidu.com",
    "imgsrc.baidu.com",
    "tb-video.bdstatic.com",
    "tiebapic.baidu.com",
];

pub const REVIEWED_TIEBA_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://tieba.baidu.com".into()),
        referer: Some("https://tieba.baidu.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
