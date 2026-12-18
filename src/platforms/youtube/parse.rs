//! Map `yt-dlp` metadata into a normalized YouTube post.

use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::{YtDlpInfo, host::is_reviewed_https_url},
    model::{MediaSource, MediaSourceKind, ResolvedPost},
};

use super::REVIEWED_MEDIA_HOSTS;

pub(super) fn build_post_from_ytdlp(requested_url: &Url, info: YtDlpInfo) -> Result<ResolvedPost> {
    if info.is_live {
        return Err(Error::UnsupportedContent("不支援 YouTube 直播串流".into()));
    }
    let canonical_url = info.webpage_url.unwrap_or_else(|| requested_url.clone());
    let cover_url = info
        .thumbnail_url
        .filter(|url| is_reviewed_https_url(url, REVIEWED_MEDIA_HOSTS));
    let source = MediaSource::new(canonical_url.clone())
        .with_provenance(MediaSourceKind::External)
        .with_codec(info.codec)
        .with_dimensions(info.width, info.height)
        .with_size_hint(info.size_hint)
        .with_duration_secs(info.duration_secs)
        .with_thumb_url(cover_url.clone());
    let mut post = if info.is_audio_only {
        ResolvedPost::new_audio(
            PlatformId::Youtube,
            info.id,
            canonical_url,
            info.title,
            cover_url,
            source,
        )
    } else {
        ResolvedPost::new_video(
            PlatformId::Youtube,
            info.id,
            canonical_url,
            info.title,
            cover_url,
            source,
            Vec::new(),
        )
    };
    post.content = info.description;
    Ok(post)
}
