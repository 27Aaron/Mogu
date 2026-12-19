use std::fmt;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::{Error, Result};

pub(crate) fn format_title(title: Option<&str>, fallback: &str) -> String {
    let value = title
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback);
    let end = value
        .char_indices()
        .nth(180)
        .map_or(value.len(), |(index, _)| index);
    value[..end].to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlatformId {
    #[serde(rename = "bangumi")]
    Bangumi,
    #[serde(rename = "bilibili")]
    Bilibili,
    #[serde(rename = "coolapk")]
    Coolapk,
    #[serde(rename = "douban")]
    Douban,
    #[serde(rename = "douyin")]
    Douyin,
    #[serde(rename = "facebook")]
    Facebook,
    #[serde(rename = "instagram")]
    Instagram,
    #[serde(rename = "jandan")]
    Jandan,
    #[serde(rename = "kuaishou")]
    Kuaishou,
    #[serde(rename = "medium")]
    Medium,
    #[serde(rename = "pipix")]
    Pipix,
    #[serde(rename = "snapchat")]
    Snapchat,
    #[serde(rename = "threads")]
    Threads,
    #[serde(rename = "tieba")]
    Tieba,
    #[serde(rename = "tiktok")]
    Tiktok,
    #[serde(rename = "toutiao")]
    Toutiao,
    #[serde(rename = "twitter")]
    Twitter,
    #[serde(rename = "weibo")]
    Weibo,
    #[serde(rename = "weixin_article", alias = "wechat_article")]
    WeixinArticle,
    #[serde(rename = "weixin_channels", alias = "wechat")]
    WeixinChannels,
    #[serde(rename = "xhs", alias = "xiaohongshu")]
    Xhs,
    #[serde(rename = "xiaoheihe")]
    Xiaoheihe,
    #[serde(rename = "youtube")]
    Youtube,
    #[serde(rename = "zhihu")]
    Zhihu,
    #[serde(rename = "zuiyou")]
    Zuiyou,
}

impl PlatformId {
    pub const ALL: [Self; 25] = [
        Self::Bangumi,
        Self::Bilibili,
        Self::Coolapk,
        Self::Douban,
        Self::Douyin,
        Self::Facebook,
        Self::Instagram,
        Self::Jandan,
        Self::Kuaishou,
        Self::Medium,
        Self::Pipix,
        Self::Snapchat,
        Self::Threads,
        Self::Tieba,
        Self::Tiktok,
        Self::Toutiao,
        Self::Twitter,
        Self::Weibo,
        Self::WeixinArticle,
        Self::WeixinChannels,
        Self::Xhs,
        Self::Xiaoheihe,
        Self::Youtube,
        Self::Zhihu,
        Self::Zuiyou,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bangumi => "bangumi",
            Self::Bilibili => "bilibili",
            Self::Coolapk => "coolapk",
            Self::Douban => "douban",
            Self::Douyin => "douyin",
            Self::Facebook => "facebook",
            Self::Instagram => "instagram",
            Self::Jandan => "jandan",
            Self::Kuaishou => "kuaishou",
            Self::Medium => "medium",
            Self::Pipix => "pipix",
            Self::Snapchat => "snapchat",
            Self::Threads => "threads",
            Self::Tieba => "tieba",
            Self::Tiktok => "tiktok",
            Self::Toutiao => "toutiao",
            Self::Twitter => "twitter",
            Self::Weibo => "weibo",
            Self::WeixinArticle => "weixin_article",
            Self::WeixinChannels => "weixin_channels",
            Self::Xhs => "xhs",
            Self::Xiaoheihe => "xiaoheihe",
            Self::Youtube => "youtube",
            Self::Zhihu => "zhihu",
            Self::Zuiyou => "zuiyou",
        }
    }

    /// Filename prefix such as `WeixinChannels` or `Douyin`.
    pub const fn file_prefix(self) -> &'static str {
        match self {
            Self::Bangumi => "Bangumi",
            Self::Bilibili => "Bilibili",
            Self::Coolapk => "Coolapk",
            Self::Douban => "Douban",
            Self::Douyin => "Douyin",
            Self::Facebook => "Facebook",
            Self::Instagram => "Instagram",
            Self::Jandan => "Jandan",
            Self::Kuaishou => "Kuaishou",
            Self::Medium => "Medium",
            Self::Pipix => "Pipix",
            Self::Snapchat => "Snapchat",
            Self::Threads => "Threads",
            Self::Tieba => "Tieba",
            Self::Tiktok => "TikTok",
            Self::Toutiao => "Toutiao",
            Self::Twitter => "Twitter",
            Self::Weibo => "Weibo",
            Self::WeixinArticle => "WeixinArticle",
            Self::WeixinChannels => "WeixinChannels",
            Self::Xhs => "Xhs",
            Self::Xiaoheihe => "Xiaoheihe",
            Self::Youtube => "YouTube",
            Self::Zhihu => "Zhihu",
            Self::Zuiyou => "Zuiyou",
        }
    }

    pub fn display_name(self) -> &'static str {
        crate::i18n::t(match self {
            Self::Bangumi => "platform.name.bangumi",
            Self::Bilibili => "platform.name.bilibili",
            Self::Coolapk => "platform.name.coolapk",
            Self::Douban => "platform.name.douban",
            Self::Douyin => "platform.name.douyin",
            Self::Facebook => "platform.name.facebook",
            Self::Instagram => "platform.name.instagram",
            Self::Jandan => "platform.name.jandan",
            Self::Kuaishou => "platform.name.kuaishou",
            Self::Medium => "platform.name.medium",
            Self::Pipix => "platform.name.pipix",
            Self::Snapchat => "platform.name.snapchat",
            Self::Threads => "platform.name.threads",
            Self::Tieba => "platform.name.tieba",
            Self::Tiktok => "platform.name.tiktok",
            Self::Toutiao => "platform.name.toutiao",
            Self::Twitter => "platform.name.twitter",
            Self::Weibo => "platform.name.weibo",
            Self::WeixinArticle => "platform.name.weixin_article",
            Self::WeixinChannels => "platform.name.weixin_channels",
            Self::Xhs => "platform.name.xhs",
            Self::Xiaoheihe => "platform.name.xiaoheihe",
            Self::Youtube => "platform.name.youtube",
            Self::Zhihu => "platform.name.zhihu",
            Self::Zuiyou => "platform.name.zuiyou",
        })
    }

    pub fn default_title(self) -> &'static str {
        crate::i18n::t(match self {
            Self::Bangumi => "platform.default_title.bangumi",
            Self::Bilibili => "platform.default_title.bilibili",
            Self::Coolapk => "platform.default_title.coolapk",
            Self::Douban => "platform.default_title.douban",
            Self::Douyin => "platform.default_title.douyin",
            Self::Facebook => "platform.default_title.facebook",
            Self::Instagram => "platform.default_title.instagram",
            Self::Jandan => "platform.default_title.jandan",
            Self::Kuaishou => "platform.default_title.kuaishou",
            Self::Medium => "platform.default_title.medium",
            Self::Pipix => "platform.default_title.pipix",
            Self::Snapchat => "platform.default_title.snapchat",
            Self::Threads => "platform.default_title.threads",
            Self::Tieba => "platform.default_title.tieba",
            Self::Tiktok => "platform.default_title.tiktok",
            Self::Toutiao => "platform.default_title.toutiao",
            Self::Twitter => "platform.default_title.twitter",
            Self::Weibo => "platform.default_title.weibo",
            Self::WeixinArticle => "platform.default_title.weixin_article",
            Self::WeixinChannels => "platform.default_title.weixin_channels",
            Self::Xhs => "platform.default_title.xhs",
            Self::Xiaoheihe => "platform.default_title.xiaoheihe",
            Self::Youtube => "platform.default_title.youtube",
            Self::Zhihu => "platform.default_title.zhihu",
            Self::Zuiyou => "platform.default_title.zuiyou",
        })
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "bangumi" | "bgm" => Some(Self::Bangumi),
            "bilibili" => Some(Self::Bilibili),
            "coolapk" => Some(Self::Coolapk),
            "douban" => Some(Self::Douban),
            "douyin" => Some(Self::Douyin),
            "facebook" | "fb" => Some(Self::Facebook),
            "instagram" | "ins" | "ig" => Some(Self::Instagram),
            "jandan" => Some(Self::Jandan),
            "kuaishou" | "ks" => Some(Self::Kuaishou),
            "medium" => Some(Self::Medium),
            "pipix" => Some(Self::Pipix),
            "snapchat" => Some(Self::Snapchat),
            "threads" => Some(Self::Threads),
            "tieba" => Some(Self::Tieba),
            "tiktok" => Some(Self::Tiktok),
            "toutiao" => Some(Self::Toutiao),
            "twitter" | "x" => Some(Self::Twitter),
            "weibo" => Some(Self::Weibo),
            "weixin_article" | "wechat_article" => Some(Self::WeixinArticle),
            "weixin_channels" | "wechat" => Some(Self::WeixinChannels),
            "xhs" | "xiaohongshu" | "rednote" => Some(Self::Xhs),
            "xiaoheihe" | "heybox" | "xhh" => Some(Self::Xiaoheihe),
            "youtube" | "ytb" | "yt" => Some(Self::Youtube),
            "zhihu" => Some(Self::Zhihu),
            "zuiyou" => Some(Self::Zuiyou),
            _ => None,
        }
    }
}

impl fmt::Display for PlatformId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    H264,
    H265,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaSourceKind {
    Derived,
    Direct,
    External,
    Generic,
    H264,
    H265,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    Audio,
    ImageSet,
    Mixed,
    RichText,
    Text,
    Unknown,
    Video,
}

#[derive(Clone)]
pub enum MediaItem {
    Video {
        primary: MediaSource,
        fallbacks: Vec<MediaSource>,
    },
    Image {
        source: MediaSource,
    },
    Audio {
        source: MediaSource,
    },
    Animation {
        source: MediaSource,
    },
    LivePhoto {
        image: MediaSource,
        video: Box<MediaSource>,
    },
}

impl fmt::Debug for MediaItem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Video { primary, fallbacks } => formatter
                .debug_struct("Video")
                .field("primary", primary)
                .field("fallback_count", &fallbacks.len())
                .finish(),
            Self::Image { source } => formatter
                .debug_struct("Image")
                .field("source", source)
                .finish(),
            Self::Audio { source } => formatter
                .debug_struct("Audio")
                .field("source", source)
                .finish(),
            Self::Animation { source } => formatter
                .debug_struct("Animation")
                .field("source", source)
                .finish(),
            Self::LivePhoto { image, video } => formatter
                .debug_struct("LivePhoto")
                .field("image", image)
                .field("video", video)
                .finish(),
        }
    }
}

enum MediaItemSources<'a> {
    Single(Option<&'a MediaSource>),
    Pair(Option<&'a MediaSource>, Option<&'a MediaSource>),
    Video(Option<&'a MediaSource>, std::slice::Iter<'a, MediaSource>),
}

impl<'a> Iterator for MediaItemSources<'a> {
    type Item = &'a MediaSource;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Single(first) => first.take(),
            Self::Pair(first, second) => first.take().or_else(|| second.take()),
            Self::Video(primary, fallbacks) => primary.take().or_else(|| fallbacks.next()),
        }
    }
}

impl MediaItem {
    pub fn live_photo(image: MediaSource, video: MediaSource) -> Self {
        Self::LivePhoto {
            image,
            video: Box::new(video),
        }
    }

    pub fn as_video(&self) -> Option<(&MediaSource, &[MediaSource])> {
        match self {
            Self::Video { primary, fallbacks } => Some((primary, fallbacks.as_slice())),
            _ => None,
        }
    }

    pub fn sources(&self) -> Vec<&MediaSource> {
        self.iter_sources().collect()
    }

    fn iter_sources(&self) -> MediaItemSources<'_> {
        match self {
            Self::Video { primary, fallbacks } => {
                MediaItemSources::Video(Some(primary), fallbacks.iter())
            }
            Self::Image { source } | Self::Audio { source } | Self::Animation { source } => {
                MediaItemSources::Single(Some(source))
            }
            Self::LivePhoto { image, video } => {
                MediaItemSources::Pair(Some(image), Some(video.as_ref()))
            }
        }
    }
}

impl ResolvedPost {
    /// Returns the mutable source at `index` in [`Self::media_sources`] order.
    pub fn media_source_at_mut(&mut self, index: usize) -> Option<&mut MediaSource> {
        let mut remaining = index;
        for item in &mut self.media {
            match item {
                MediaItem::Video { primary, fallbacks } => {
                    if remaining == 0 {
                        return Some(primary);
                    }
                    remaining -= 1;
                    if remaining < fallbacks.len() {
                        return Some(&mut fallbacks[remaining]);
                    }
                    remaining -= fallbacks.len();
                }
                MediaItem::Image { source }
                | MediaItem::Audio { source }
                | MediaItem::Animation { source } => {
                    if remaining == 0 {
                        return Some(source);
                    }
                    remaining -= 1;
                }
                MediaItem::LivePhoto { image, video } => {
                    if remaining == 0 {
                        return Some(image);
                    }
                    remaining -= 1;
                    if remaining == 0 {
                        return Some(video.as_mut());
                    }
                    remaining -= 1;
                }
            }
        }
        None
    }
}

#[derive(Clone)]
pub struct MediaSource {
    pub url: Url,
    pub codec: VideoCodec,
    pub provenance: MediaSourceKind,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub size_hint: Option<u64>,
    pub decode_key: Option<u64>,
    /// Human-readable quality tag, when known.
    pub label: Option<String>,
    /// Approximate bitrate in bits per second.
    pub bitrate_bps: Option<u64>,
    pub duration_secs: Option<u64>,
    pub thumb_url: Option<Url>,
}

impl MediaSource {
    pub fn new(url: Url) -> Self {
        Self {
            url,
            codec: VideoCodec::Unknown,
            provenance: MediaSourceKind::Direct,
            width: None,
            height: None,
            size_hint: None,
            decode_key: None,
            label: None,
            bitrate_bps: None,
            duration_secs: None,
            thumb_url: None,
        }
    }

    pub fn with_dimensions(mut self, width: Option<u32>, height: Option<u32>) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    pub fn with_duration_secs(mut self, duration_secs: Option<u64>) -> Self {
        self.duration_secs = duration_secs.filter(|secs| *secs > 0);
        self
    }

    pub fn with_thumb_url(mut self, thumb_url: Option<Url>) -> Self {
        self.thumb_url = thumb_url;
        self
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn with_codec(mut self, codec: VideoCodec) -> Self {
        self.codec = codec;
        self
    }

    pub fn with_provenance(mut self, provenance: MediaSourceKind) -> Self {
        self.provenance = provenance;
        self
    }

    pub fn with_size_hint(mut self, size_hint: Option<u64>) -> Self {
        self.size_hint = size_hint;
        self
    }

    pub fn with_bitrate_bps(mut self, bitrate_bps: Option<u64>) -> Self {
        self.bitrate_bps = bitrate_bps;
        self
    }
    /// Returns the explicit label or a resolution-derived fallback.
    pub fn quality_label(&self) -> String {
        if let Some(label) = self
            .label
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return label.to_owned();
        }
        if let Some(tier) = resolution_tier_label(self.width, self.height) {
            return tier.to_owned();
        }
        match self.provenance {
            MediaSourceKind::H264 => "H264".into(),
            MediaSourceKind::H265 => "H265".into(),
            MediaSourceKind::Direct => "direct".into(),
            MediaSourceKind::Derived => "derived".into(),
            MediaSourceKind::External => "yt-dlp".into(),
            MediaSourceKind::Generic => "generic".into(),
        }
    }

    /// Returns a one-line, URL-free quality summary.
    pub fn quality_summary(&self) -> String {
        let mut summary = self.quality_label();
        summary.reserve(96);
        if let (Some(w), Some(h)) = (self.width, self.height) {
            append_summary_part(&mut summary, format_args!("{w}×{h}"));
        }
        if let Some(bps) = self.bitrate_bps.filter(|v| *v > 0) {
            append_bitrate(&mut summary, bps);
        }
        if let Some(bytes) = self.size_hint.filter(|v| *v > 0) {
            append_bytes_short(&mut summary, bytes);
        }
        let codec = match self.codec {
            VideoCodec::H264 => Some("h264"),
            VideoCodec::H265 => Some("h265"),
            VideoCodec::Unknown => None,
        };
        if let Some(codec) = codec {
            append_summary_part(&mut summary, codec);
        }
        match self.provenance {
            MediaSourceKind::H264 | MediaSourceKind::H265 => {}
            MediaSourceKind::Direct => append_summary_part(&mut summary, "origin"),
            MediaSourceKind::Derived => append_summary_part(&mut summary, "derived"),
            MediaSourceKind::External => append_summary_part(&mut summary, "yt-dlp"),
            MediaSourceKind::Generic => append_summary_part(&mut summary, "generic"),
        }
        if self.decode_key.is_some() {
            append_summary_part(&mut summary, "encrypted");
        }
        summary
    }
}

fn append_summary_part(summary: &mut String, part: impl fmt::Display) {
    use fmt::Write as _;

    write!(summary, "  ·  {part}").expect("writing to a String cannot fail");
}

/// Maps the shorter frame edge to a common resolution tier.
pub fn resolution_tier_label(width: Option<u32>, height: Option<u32>) -> Option<&'static str> {
    let short = match (width, height) {
        (Some(w), Some(h)) => w.min(h),
        (Some(w), None) => w,
        (None, Some(h)) => h,
        (None, None) => return None,
    };
    Some(match short {
        n if n >= 2160 => "2160p",
        n if n >= 1440 => "1440p",
        n if n >= 1080 => "1080p",
        n if n >= 720 => "720p",
        n if n >= 540 => "540p",
        n if n >= 480 => "480p",
        n if n >= 360 => "360p",
        n if n >= 240 => "240p",
        _ => return None,
    })
}

fn append_bitrate(summary: &mut String, bps: u64) {
    if bps >= 1_000_000 {
        append_summary_part(
            summary,
            format_args!("{:.1} Mbps", bps as f64 / 1_000_000.0),
        );
    } else if bps >= 1_000 {
        append_summary_part(summary, format_args!("{:.0} kbps", bps as f64 / 1_000.0));
    } else {
        append_summary_part(summary, format_args!("{bps} bps"));
    }
}

fn append_bytes_short(summary: &mut String, bytes: u64) {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let n = bytes as f64;
    if n >= GB {
        append_summary_part(summary, format_args!("{:.2} GB", n / GB));
    } else if n >= MB {
        append_summary_part(summary, format_args!("{:.1} MB", n / MB));
    } else if n >= KB {
        append_summary_part(summary, format_args!("{:.0} KB", n / KB));
    } else {
        append_summary_part(summary, format_args!("{bytes} B"));
    }
}

impl fmt::Debug for MediaSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MediaSource")
            .field("host", &self.url.host_str().unwrap_or("<invalid>"))
            .field("url", &"<redacted>")
            .field("codec", &self.codec)
            .field("provenance", &self.provenance)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("size_hint", &self.size_hint)
            .field("has_decode_key", &self.decode_key.is_some())
            .field("label", &self.label)
            .field("bitrate_bps", &self.bitrate_bps)
            .field("duration_secs", &self.duration_secs)
            .field("has_thumb", &self.thumb_url.is_some())
            .finish()
    }
}

/// Normalized platform post with validated media invariants.
#[derive(Clone)]
pub struct ResolvedPost {
    pub platform: PlatformId,
    pub post_id: String,
    pub canonical_url: Url,
    pub title: Option<String>,
    /// Article body in Markdown, when the platform provides text content.
    pub content: Option<String>,
    pub cover_url: Option<Url>,
    pub kind: ContentKind,
    pub media: Vec<MediaItem>,
}

impl fmt::Debug for ResolvedPost {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedPost")
            .field("platform", &self.platform)
            .field("post_id", &self.post_id)
            .field("canonical_url", &"<redacted>")
            .field("title", &self.title)
            .field("content_len", &self.content.as_ref().map(String::len))
            .field("kind", &self.kind)
            .field("media_count", &self.media.len())
            .field("has_cover", &self.cover_url.is_some())
            .field("primary_video", &self.primary_video())
            .finish()
    }
}

impl ResolvedPost {
    pub fn new_video(
        platform: PlatformId,
        post_id: impl Into<String>,
        canonical_url: Url,
        title: Option<String>,
        cover_url: Option<Url>,
        video: MediaSource,
        fallback_videos: Vec<MediaSource>,
    ) -> Self {
        Self {
            platform,
            post_id: post_id.into(),
            canonical_url,
            title,
            content: None,
            cover_url,
            kind: ContentKind::Video,
            media: vec![MediaItem::Video {
                primary: video,
                fallbacks: fallback_videos,
            }],
        }
    }

    pub fn new_image_set(
        platform: PlatformId,
        post_id: impl Into<String>,
        canonical_url: Url,
        title: Option<String>,
        cover_url: Option<Url>,
        images: Vec<MediaSource>,
    ) -> Result<Self> {
        if images.is_empty() {
            return Err(Error::MediaUnavailable);
        }
        Ok(Self {
            platform,
            post_id: post_id.into(),
            canonical_url,
            title,
            content: None,
            cover_url,
            kind: ContentKind::ImageSet,
            media: images
                .into_iter()
                .map(|source| MediaItem::Image { source })
                .collect(),
        })
    }

    /// Builds a post whose media items stay in the given order as independent
    /// files. Use this for mixed video and image posts.
    pub fn new_mixed(
        platform: PlatformId,
        post_id: impl Into<String>,
        canonical_url: Url,
        title: Option<String>,
        cover_url: Option<Url>,
        media: Vec<MediaItem>,
    ) -> Result<Self> {
        if media.is_empty() {
            return Err(Error::MediaUnavailable);
        }
        Ok(Self {
            platform,
            post_id: post_id.into(),
            canonical_url,
            title,
            content: None,
            cover_url,
            kind: ContentKind::Mixed,
            media,
        })
    }

    pub fn new_audio(
        platform: PlatformId,
        post_id: impl Into<String>,
        canonical_url: Url,
        title: Option<String>,
        cover_url: Option<Url>,
        audio: MediaSource,
    ) -> Self {
        Self {
            platform,
            post_id: post_id.into(),
            canonical_url,
            title,
            content: None,
            cover_url,
            kind: ContentKind::Audio,
            media: vec![MediaItem::Audio { source: audio }],
        }
    }

    pub fn new_text(
        platform: PlatformId,
        post_id: impl Into<String>,
        canonical_url: Url,
        title: Option<String>,
        content: Option<String>,
    ) -> Result<Self> {
        let content = content
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let title = title
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        if title.is_none() && content.is_none() {
            return Err(Error::MediaUnavailable);
        }
        Ok(Self {
            platform,
            post_id: post_id.into(),
            canonical_url,
            title,
            content,
            cover_url: None,
            kind: ContentKind::Text,
            media: Vec::new(),
        })
    }

    pub fn new_rich_text(
        platform: PlatformId,
        post_id: impl Into<String>,
        canonical_url: Url,
        title: Option<String>,
        cover_url: Option<Url>,
        content: Option<String>,
        media: Vec<MediaItem>,
    ) -> Result<Self> {
        let content = content
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let title = title
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        if title.is_none() && content.is_none() && media.is_empty() {
            return Err(Error::MediaUnavailable);
        }
        Ok(Self {
            platform,
            post_id: post_id.into(),
            canonical_url,
            title,
            content,
            cover_url,
            kind: ContentKind::RichText,
            media,
        })
    }

    /// Attaches platform-provided article text (Markdown), dropping blanks.
    pub fn with_content(mut self, content: Option<String>) -> Self {
        self.content = content
            .map(|content| content.trim().to_owned())
            .filter(|content| !content.is_empty());
        self
    }

    /// Returns a best-effort plain-text view of [`Self::content`] with common
    /// Markdown image/link markers stripped.
    pub fn plaintext_content(&self) -> Option<String> {
        let raw = self.content.as_deref()?;
        let mut out = String::with_capacity(raw.len());
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("![") && trimmed.ends_with(')') {
                continue;
            }
            let cleaned = trimmed
                .trim_start_matches('#')
                .trim_start_matches('>')
                .trim();
            if cleaned.is_empty() {
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                }
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(cleaned);
        }
        let result = out.trim().to_owned();
        (!result.is_empty()).then_some(result)
    }

    /// Iterates primary, fallback, then remaining media sources.
    pub fn media_sources(&self) -> impl Iterator<Item = &MediaSource> {
        self.media.iter().flat_map(MediaItem::iter_sources)
    }

    pub fn primary_video(&self) -> Option<&MediaSource> {
        self.media
            .iter()
            .find_map(|item| item.as_video().map(|(primary, _)| primary))
    }

    /// Returns fallback sources for the first video item.
    pub fn video_fallbacks(&self) -> &[MediaSource] {
        self.media
            .iter()
            .find_map(|item| item.as_video().map(|(_, fallbacks)| fallbacks))
            .unwrap_or(&[])
    }

    pub fn require_primary_video(&self) -> Result<&MediaSource> {
        self.primary_video().ok_or(Error::MediaUnavailable)
    }

    pub fn display_title(&self) -> String {
        self.display_title_or(self.platform.default_title())
    }

    pub fn display_title_or(&self, fallback: &str) -> String {
        format_title(self.title.as_deref(), fallback)
    }

    /// Returns `{platform}_{canonical_path_slug}` without an extension.
    pub fn download_file_stem(&self) -> String {
        download_file_stem(self.platform, &self.canonical_url, &self.post_id)
    }
}

pub fn download_file_stem(platform: PlatformId, canonical_url: &Url, post_id: &str) -> String {
    // Query-form URLs (such as `/s`, `/post?pid=...`, `/watch?v=...`) end in a
    // non-identifier path segment; use the derived post id for a stable,
    // collision-free stem.
    if matches!(
        platform,
        PlatformId::Facebook | PlatformId::WeixinArticle | PlatformId::Youtube | PlatformId::Zuiyou
    ) {
        let slug = sanitize_filename_component(post_id);
        if !slug.is_empty() {
            return format!("{}_{slug}", platform.file_prefix());
        }
    }
    let from_canonical = canonical_url
        .path_segments()
        .into_iter()
        .flatten()
        .rfind(|segment| !segment.is_empty());
    let slug = sanitize_filename_component(from_canonical.unwrap_or(post_id));
    let slug = if slug.is_empty() {
        sanitize_filename_component(post_id)
    } else {
        slug
    };
    let mut slug = if slug.is_empty() {
        "media".to_owned()
    } else {
        slug
    };
    if platform == PlatformId::Bilibili
        && let Some(page) = canonical_url
            .query_pairs()
            .find(|(key, _)| key.eq_ignore_ascii_case("p"))
            .and_then(|(_, value)| value.parse::<usize>().ok())
            .filter(|page| *page > 1)
    {
        slug.push_str("_p");
        slug.push_str(&page.to_string());
    }
    format!("{}_{slug}", platform.file_prefix())
}

pub(crate) fn sanitize_filename_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(120));
    for ch in raw.chars().take(120) {
        match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' => out.push(ch),
            '_' if !out.is_empty() => out.push(ch),
            '_' => {}
            _ => {
                if !out.is_empty() && !out.ends_with('_') {
                    out.push('_');
                }
            }
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_source(path: &str) -> MediaSource {
        MediaSource {
            url: Url::parse(&format!("https://cdn.example/{path}")).unwrap(),
            codec: VideoCodec::H264,
            provenance: MediaSourceKind::Direct,
            width: Some(720),
            height: Some(1280),
            size_hint: None,
            decode_key: None,
            label: None,
            bitrate_bps: None,
            duration_secs: None,
            thumb_url: None,
        }
    }

    #[test]
    fn resolution_tier_label_uses_shorter_edge() {
        assert_eq!(resolution_tier_label(Some(1920), Some(1080)), Some("1080p"));
        assert_eq!(resolution_tier_label(Some(1080), Some(1920)), Some("1080p"));
        assert_eq!(resolution_tier_label(Some(720), Some(1280)), Some("720p"));
        assert_eq!(resolution_tier_label(None, None), None);
    }

    #[test]
    fn quality_summary_includes_label_dims_and_codec() {
        let source = MediaSource {
            url: Url::parse("https://cdn.example/v.mp4").unwrap(),
            codec: VideoCodec::H264,
            provenance: MediaSourceKind::Direct,
            width: Some(1080),
            height: Some(1920),
            size_hint: Some(8_500_000),
            decode_key: None,
            label: Some("1080p".into()),
            bitrate_bps: Some(2_000_000),
            duration_secs: None,
            thumb_url: None,
        };
        let summary = source.quality_summary();
        assert!(summary.contains("1080p"));
        assert!(summary.contains("1080×1920"));
        assert!(summary.contains("Mbps"));
        assert!(summary.contains("h264"));
    }

    #[test]
    fn download_file_stem_uses_platform_and_canonical_path_slug() {
        let post = ResolvedPost::new_video(
            PlatformId::WeixinChannels,
            "export/UzFfBgAAxN6nSDBBUACfjMzT4DCgIrzfaAMsA2Z5MZdjdIWLCi-NdGBi-Q",
            Url::parse("https://weixin.qq.com/sph/AzJ7CGPYWD").unwrap(),
            Some("免費領強力道具！零氪也能當大佬！".into()),
            None,
            sample_source("v.mp4"),
            Vec::new(),
        );
        assert_eq!(post.download_file_stem(), "WeixinChannels_AzJ7CGPYWD");

        assert_eq!(
            download_file_stem(
                PlatformId::Douyin,
                &Url::parse("https://www.douyin.com/video/7661946724177829115").unwrap(),
                "7661946724177829115",
            ),
            "Douyin_7661946724177829115"
        );
        assert_eq!(
            download_file_stem(
                PlatformId::Bilibili,
                &Url::parse("https://www.bilibili.com/video/BV1GJ411x7h7").unwrap(),
                "170001",
            ),
            "Bilibili_BV1GJ411x7h7"
        );
        assert_eq!(
            download_file_stem(
                PlatformId::Bilibili,
                &Url::parse("https://www.bilibili.com/video/BV1GJ411x7h7?p=2").unwrap(),
                "170001",
            ),
            "Bilibili_BV1GJ411x7h7_p2"
        );
        assert_eq!(
            download_file_stem(
                PlatformId::WeixinArticle,
                &Url::parse("https://mp.weixin.qq.com/s/AbCdEf123456").unwrap(),
                "AbCdEf123456",
            ),
            "WeixinArticle_AbCdEf123456"
        );
        // The query-form path segment is `/s`, so the stem must come from the
        // derived post id instead.
        assert_eq!(
            download_file_stem(
                PlatformId::WeixinArticle,
                &Url::parse("https://mp.weixin.qq.com/s?__biz=abc&mid=42&idx=1&sn=deadbeef")
                    .unwrap(),
                "deadbeef",
            ),
            "WeixinArticle_deadbeef"
        );
        assert_eq!(
            download_file_stem(
                PlatformId::Zuiyou,
                &Url::parse("https://share.xiaochuankeji.cn/hybrid/share/post?pid=423835942")
                    .unwrap(),
                "423835942",
            ),
            "Zuiyou_423835942"
        );
        assert_eq!(
            download_file_stem(
                PlatformId::Youtube,
                &Url::parse("https://www.youtube.com/watch?v=dQw4w9WgXcQ").unwrap(),
                "dQw4w9WgXcQ",
            ),
            "YouTube_dQw4w9WgXcQ"
        );
        assert_eq!(
            download_file_stem(
                PlatformId::Facebook,
                &Url::parse("https://www.facebook.com/watch?v=9876543210").unwrap(),
                "9876543210",
            ),
            "Facebook_9876543210"
        );
    }

    #[test]
    fn sanitize_filename_component_strips_path_separators() {
        assert_eq!(
            sanitize_filename_component("export/UzFf-BgAA"),
            "export_UzFf-BgAA"
        );
        assert_eq!(sanitize_filename_component("___"), "");
    }

    #[test]
    fn new_video_stores_primary_and_fallbacks_in_media() {
        let primary = sample_source("a.mp4");
        let fallback = sample_source("b.mp4");
        let post = ResolvedPost::new_video(
            PlatformId::Douyin,
            "7661946724177829115",
            Url::parse("https://www.douyin.com/video/7661946724177829115").unwrap(),
            Some("t".into()),
            None,
            primary.clone(),
            vec![fallback.clone()],
        );
        assert_eq!(post.kind, ContentKind::Video);
        assert_eq!(post.media.len(), 1);
        assert_eq!(
            post.primary_video().map(|s| s.url.as_str()),
            Some(primary.url.as_str())
        );
        assert_eq!(post.video_fallbacks().len(), 1);
        assert_eq!(post.video_fallbacks()[0].url, fallback.url);
        assert_eq!(post.media_sources().count(), 2);
        assert_eq!(
            post.require_primary_video().unwrap().url.as_str(),
            primary.url.as_str()
        );
    }

    #[test]
    fn with_content_trims_and_drops_blank_content() {
        let post = ResolvedPost::new_video(
            PlatformId::Douyin,
            "7661946724177829115",
            Url::parse("https://www.douyin.com/video/7661946724177829115").unwrap(),
            None,
            None,
            sample_source("a.mp4"),
            Vec::new(),
        );
        assert!(post.content.is_none());

        let post = post.with_content(Some("  \n ".into()));
        assert!(post.content.is_none());

        let post = post.with_content(Some("  # 標題\n\n正文  ".into()));
        assert_eq!(post.content.as_deref(), Some("# 標題\n\n正文"));
    }

    #[test]
    fn mutable_source_lookup_follows_media_source_order() {
        let mut post = ResolvedPost::new_video(
            PlatformId::Douyin,
            "7661946724177829115",
            Url::parse("https://www.douyin.com/video/7661946724177829115").unwrap(),
            None,
            None,
            sample_source("primary.mp4"),
            vec![sample_source("fallback.mp4")],
        );
        post.media.push(MediaItem::Image {
            source: sample_source("cover.jpg"),
        });

        post.media_source_at_mut(1).unwrap().size_hint = Some(42);
        assert_eq!(post.media_sources().nth(1).unwrap().size_hint, Some(42));
        assert_eq!(
            post.media_source_at_mut(2).unwrap().url.path(),
            "/cover.jpg"
        );
        assert!(post.media_source_at_mut(3).is_none());
    }

    #[test]
    fn image_sets_require_at_least_one_source() {
        let result = ResolvedPost::new_image_set(
            PlatformId::Douyin,
            "7661946724177829115",
            Url::parse("https://www.douyin.com/note/7661946724177829115").unwrap(),
            None,
            None,
            Vec::new(),
        );
        assert!(matches!(result, Err(Error::MediaUnavailable)));
    }

    #[test]
    fn mixed_posts_require_at_least_one_item() {
        let result = ResolvedPost::new_mixed(
            PlatformId::Zuiyou,
            "423835942",
            Url::parse("https://share.xiaochuankeji.cn/hybrid/share/post?pid=423835942").unwrap(),
            None,
            None,
            Vec::new(),
        );
        assert!(matches!(result, Err(Error::MediaUnavailable)));
    }

    #[test]
    fn mixed_posts_preserve_media_item_order() {
        let post = ResolvedPost::new_mixed(
            PlatformId::Zuiyou,
            "423835942",
            Url::parse("https://share.xiaochuankeji.cn/hybrid/share/post?pid=423835942").unwrap(),
            Some("混合貼文".into()),
            Some(sample_source("cover.jpg").url),
            vec![
                MediaItem::Image {
                    source: sample_source("one.jpg"),
                },
                MediaItem::Video {
                    primary: sample_source("clip.mp4"),
                    fallbacks: Vec::new(),
                },
                MediaItem::Image {
                    source: sample_source("two.jpg"),
                },
            ],
        )
        .expect("mixed post");

        assert_eq!(post.kind, ContentKind::Mixed);
        assert_eq!(post.media.len(), 3);
        let paths = post
            .media_sources()
            .map(|source| source.url.path().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(paths, ["/one.jpg", "/clip.mp4", "/two.jpg"]);
    }

    #[test]
    fn display_title_uses_platform_default_and_unicode_safe_limit() {
        let mut post = ResolvedPost::new_video(
            PlatformId::Bilibili,
            "BV1GJ411x7h7",
            Url::parse("https://www.bilibili.com/video/BV1GJ411x7h7").unwrap(),
            Some("  ".into()),
            None,
            sample_source("a.mp4"),
            Vec::new(),
        );
        assert_eq!(post.display_title(), "Bilibili Video");

        post.title = Some("界".repeat(200));
        assert_eq!(post.display_title().chars().count(), 180);
    }
}
