use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::{YtDlpInfo, host::is_reviewed_https_url},
    model::{MediaSource, MediaSourceKind, ResolvedPost},
};

use super::REVIEWED_MEDIA_HOSTS;

pub(super) fn build_post_from_ytdlp(requested_url: &Url, info: YtDlpInfo) -> Result<ResolvedPost> {
    if info.is_live {
        return Err(Error::UnsupportedContent(
            crate::i18n::t("platform.youtube.live_unsupported").into(),
        ));
    }
    let canonical_url = info
        .webpage_url
        .filter(is_allowed_youtube_webpage)
        .unwrap_or_else(|| requested_url.clone());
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

fn is_allowed_youtube_webpage(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| {
            let h = host.to_ascii_lowercase();
            h == "youtube.com" || h.ends_with(".youtube.com") || h == "youtu.be"
        })
}
