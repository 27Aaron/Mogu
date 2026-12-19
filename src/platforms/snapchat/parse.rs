use url::Url;

use crate::{
    PlatformId, Result, media::YtDlpInfo, model::ResolvedPost, platforms::util::build_ytdlp_post,
};

use super::REVIEWED_MEDIA_HOSTS;

pub(super) fn build_post_from_ytdlp(requested_url: &Url, info: YtDlpInfo) -> Result<ResolvedPost> {
    let canonical_url = info
        .webpage_url
        .clone()
        .filter(is_allowed_snapchat_webpage)
        .unwrap_or_else(|| requested_url.clone());
    let post_id = info.id.clone();
    build_ytdlp_post(
        PlatformId::Snapchat,
        post_id,
        canonical_url,
        info,
        REVIEWED_MEDIA_HOSTS,
        false,
        "media.ytdlp.live_unsupported",
    )
}

fn is_allowed_snapchat_webpage(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            let h = host.to_ascii_lowercase();
            h == "snapchat.com" || h.ends_with(".snapchat.com")
        })
}
