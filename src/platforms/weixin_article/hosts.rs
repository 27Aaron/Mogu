//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

pub(super) use crate::platforms::util::DESKTOP_USER_AGENT as USER_AGENT_VALUE;

/// Reviewed exact-match media hosts. Article images are served from `mmbiz.qpic.cn`.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &["mmbiz.qpic.cn"];

pub const REVIEWED_WEIXIN_ARTICLE_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://mp.weixin.qq.com".into()),
        referer: Some("https://mp.weixin.qq.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
