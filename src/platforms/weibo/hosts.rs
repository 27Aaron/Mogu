//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

pub(super) const USER_AGENT_VALUE: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/// Reviewed exact-match media hosts. Post images use the `wx*.sinaimg.cn`
/// image CDN; videos use the Weibo video CDN or the exact video host.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[
    "f.video.weibocdn.com",
    "g.us.sinaimg.cn",
    "livephoto.us.sinaimg.cn",
    "us.sinaimg.cn",
    "video.weibo.com",
    "ww1.sinaimg.cn",
    "ww2.sinaimg.cn",
    "ww3.sinaimg.cn",
    "ww4.sinaimg.cn",
    "wx1.sinaimg.cn",
    "wx2.sinaimg.cn",
    "wx3.sinaimg.cn",
    "wx4.sinaimg.cn",
];

pub const REVIEWED_WEIBO_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://weibo.com".into()),
        referer: Some("https://weibo.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
