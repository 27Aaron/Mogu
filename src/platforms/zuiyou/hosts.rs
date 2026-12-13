//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

pub(super) const USER_AGENT_VALUE: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/// Reviewed exact-match media hosts. Current posts use the `izuiyou.com` web
/// CDN; older posts use the concrete Kuaishou-backed `yximgs.com` hosts.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[
    "js2.a.yximgs.com",
    "jsmov2.a.yximgs.com",
    "tbfile.izuiyou.com",
    "tx2.a.yximgs.com",
    "txzuiyou.izuiyou.com",
    "web-f01.izuiyou.com",
    "web-v01.izuiyou.com",
];

pub const REVIEWED_ZUIYOU_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://share.xiaochuankeji.cn".into()),
        referer: Some("https://share.xiaochuankeji.cn/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
