use url::Url;

use crate::{
    PlatformId, Result, media::YtDlpInfo, model::ResolvedPost, platforms::util::build_ytdlp_post,
};

use super::{REVIEWED_MEDIA_HOSTS, share::is_supported_facebook_url};

pub(super) fn build_post_from_ytdlp(requested_url: &Url, info: YtDlpInfo) -> Result<ResolvedPost> {
    let canonical_url = info
        .webpage_url
        .clone()
        .filter(is_supported_facebook_url)
        .unwrap_or_else(|| requested_url.clone());
    let post_id = info.id.clone();
    build_ytdlp_post(
        PlatformId::Facebook,
        post_id,
        canonical_url,
        info,
        REVIEWED_MEDIA_HOSTS,
        false,
        "media.ytdlp.live_unsupported",
    )
}
