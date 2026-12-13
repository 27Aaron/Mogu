//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

pub(super) const USER_AGENT_VALUE: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/// Reviewed exact-match media hosts. Article images are served from `mmbiz.qpic.cn`.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &["mmbiz.qpic.cn"];

pub const REVIEWED_WECHAT_ARTICLE_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://mp.weixin.qq.com".into()),
        referer: Some("https://mp.weixin.qq.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
