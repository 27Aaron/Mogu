use std::fmt;

use serde::{Deserialize, Serialize};

/// Supported platforms. Keep variants in alphabetical order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformId {
    Bilibili,
    Douyin,
    Twitter,
    Weibo,
}

impl PlatformId {
    pub const ALL: [Self; 4] = [Self::Bilibili, Self::Douyin, Self::Twitter, Self::Weibo];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bilibili => "bilibili",
            Self::Douyin => "douyin",
            Self::Twitter => "twitter",
            Self::Weibo => "weibo",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Bilibili => "哔哩哔哩",
            Self::Douyin => "抖音",
            Self::Twitter => "推特",
            Self::Weibo => "微博",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bilibili" => Some(Self::Bilibili),
            "douyin" => Some(Self::Douyin),
            "twitter" => Some(Self::Twitter),
            "weibo" => Some(Self::Weibo),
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
pub enum PostKind {
    Text,
    Image,
    Video,
    #[serde(rename = "multimedia")]
    Mixed,
    Music,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
    Gif,
    LivePhoto,
    Audio,
}

/// A normalized media reference that can be downloaded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaItem {
    #[serde(rename = "type")]
    pub kind: MediaKind,
    /// Primary URL. For live photos this is the still image.
    pub url: String,
    /// Video URL for live photos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_url: Option<String>,
    /// Optional separate audio stream (DASH) to merge with this video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_url: Option<String>,
    /// Alternative audio stream URLs for DASH videos.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audio_backup_urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// Alternative URLs for the same file, tried in order when the primary fails.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backup_urls: Vec<String>,
}

impl MediaItem {
    pub fn image(url: String, thumb_url: Option<String>, width: u32, height: u32) -> Self {
        Self {
            kind: MediaKind::Image,
            url,
            video_url: None,
            audio_url: None,
            audio_backup_urls: Vec::new(),
            thumb_url,
            width,
            height,
            duration: None,
            backup_urls: Vec::new(),
        }
    }

    pub fn video(
        url: String,
        thumb_url: Option<String>,
        width: u32,
        height: u32,
        duration: Option<f64>,
        backup_urls: Vec<String>,
    ) -> Self {
        Self {
            kind: MediaKind::Video,
            url,
            video_url: None,
            audio_url: None,
            audio_backup_urls: Vec::new(),
            thumb_url,
            width,
            height,
            duration,
            backup_urls,
        }
    }

    pub fn gif(url: String, thumb_url: Option<String>, width: u32, height: u32) -> Self {
        Self {
            kind: MediaKind::Gif,
            url,
            video_url: None,
            audio_url: None,
            audio_backup_urls: Vec::new(),
            thumb_url,
            width,
            height,
            duration: None,
            backup_urls: Vec::new(),
        }
    }

    pub fn live_photo(
        image_url: String,
        video_url: String,
        thumb_url: Option<String>,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            kind: MediaKind::LivePhoto,
            url: image_url,
            video_url: Some(video_url),
            audio_url: None,
            audio_backup_urls: Vec::new(),
            thumb_url,
            width,
            height,
            duration: None,
            backup_urls: Vec::new(),
        }
    }

    pub fn audio(
        url: String,
        thumb_url: Option<String>,
        duration: Option<f64>,
        backup_urls: Vec<String>,
    ) -> Self {
        Self {
            kind: MediaKind::Audio,
            url,
            video_url: None,
            audio_url: None,
            audio_backup_urls: Vec::new(),
            thumb_url,
            width: 0,
            height: 0,
            duration,
            backup_urls,
        }
    }
}

/// A resolved post ready for display, JSON output, or download.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Post {
    pub platform: PlatformId,
    pub id: String,
    #[serde(rename = "type")]
    pub kind: PostKind,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub content: String,
    pub raw_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default)]
    pub media: Vec<MediaItem>,
}

impl Post {
    /// Filesystem-safe stem derived from the title or content.
    pub fn name(&self) -> String {
        let source = if !self.title.trim().is_empty() {
            self.title.as_str()
        } else {
            self.content.as_str()
        };
        slugify(source, 50).unwrap_or_else(|| format!("{}_{}", self.platform.as_str(), self.id))
    }
}

fn slugify(input: &str, max_chars: usize) -> Option<String> {
    let mut out = String::new();
    let mut count = 0usize;
    let mut pending_separator = false;

    for ch in input.chars() {
        if count >= max_chars {
            break;
        }
        if ch.is_alphanumeric() || ch == '_' {
            if pending_separator && !out.is_empty() {
                out.push('-');
                count += 1;
                if count >= max_chars {
                    break;
                }
            }
            out.push(ch);
            count += 1;
            pending_separator = false;
        } else if !out.is_empty() {
            pending_separator = true;
        }
    }

    let trimmed = out.trim_matches('-').trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_keeps_unicode_and_collapses_separators() {
        assert_eq!(slugify("第一行 标题!!", 50).as_deref(), Some("第一行-标题"));
        assert_eq!(slugify("/..\\  ", 50), None);
        assert_eq!(slugify("abcdef", 3).as_deref(), Some("abc"));
    }

    #[test]
    fn post_name_falls_back_to_platform_and_id() {
        let post = Post {
            platform: PlatformId::Weibo,
            id: "ABC123".into(),
            kind: PostKind::Text,
            title: String::new(),
            content: "!!!".into(),
            raw_url: String::new(),
            author: None,
            media: Vec::new(),
        };
        assert_eq!(post.name(), "weibo_ABC123");
    }
}
