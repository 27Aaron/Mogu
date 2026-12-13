//! Reviewed media hosts and download request identity.

use crate::media::DownloadRequestIdentity;

pub(super) const USER_AGENT_VALUE: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/// Reviewed exact-match media hosts. Article images use the signed
/// `toutiaoimg.com` CDN; videos use the Toutiao VOD CDNs and Xigua fallbacks.
pub const REVIEWED_MEDIA_HOSTS: &[&str] = &[
    "p26-sign.toutiaoimg.com",
    "p3-sign.toutiaoimg.com",
    "p6-sign.toutiaoimg.com",
    "p9-sign.toutiaoimg.com",
    "v26-cha.toutiaovod.com",
    "v26-default.ixigua.com",
    "v26-v-mps-tt.toutiao.com",
    "v3-cha.toutiaovod.com",
    "v3-default.ixigua.com",
    "v3-v-mps-tt.toutiao.com",
    "v9-default.ixigua.com",
    "v9-v-mps-tt.toutiao.com",
];

pub const REVIEWED_TOUTIAO_MEDIA_HOSTS: &[&str] = REVIEWED_MEDIA_HOSTS;

pub fn download_identity() -> DownloadRequestIdentity {
    DownloadRequestIdentity {
        origin: Some("https://www.toutiao.com".into()),
        referer: Some("https://www.toutiao.com/".into()),
        user_agent: Some(USER_AGENT_VALUE.into()),
    }
}
