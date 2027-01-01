use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformId {
    Bilibili,
    Douyin,
    Twitter,
    Weibo,
    WechatChannels,
}
impl PlatformId {
    pub const ALL: [Self; 5] = [
        Self::Bilibili,
        Self::Douyin,
        Self::Twitter,
        Self::Weibo,
        Self::WechatChannels,
    ];
    pub(crate) const fn index(self) -> usize {
        self as usize
    }
    pub const fn as_str(self) -> &'static str {
        ["bilibili", "douyin", "twitter", "weibo", "wechat_channels"][self as usize]
    }
    pub const fn display_name(self) -> &'static str {
        ["哔哩哔哩", "抖音", "推特", "微博", "微信视频号"][self as usize]
    }
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|id| id.as_str().eq_ignore_ascii_case(raw.trim()))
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
impl PostKind {
    pub const fn as_str(self) -> &'static str {
        ["text", "image", "video", "multimedia", "music"][self as usize]
    }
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
impl MediaKind {
    pub const fn as_str(self) -> &'static str {
        ["image", "video", "gif", "live_photo", "audio"][self as usize]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaItem {
    #[serde(rename = "type")]
    pub kind: MediaKind,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_url: Option<String>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backup_urls: Vec<String>,
}

impl MediaItem {
    fn base(
        kind: MediaKind,
        url: String,
        thumb_url: Option<String>,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            kind,
            url,
            video_url: None,
            audio_url: None,
            audio_backup_urls: vec![],
            thumb_url,
            width,
            height,
            duration: None,
            backup_urls: vec![],
        }
    }
    pub fn image(u: String, th: Option<String>, w: u32, h: u32) -> Self {
        Self::base(MediaKind::Image, u, th, w, h)
    }
    pub fn gif(u: String, th: Option<String>, w: u32, h: u32) -> Self {
        Self::base(MediaKind::Gif, u, th, w, h)
    }
    pub fn video(
        u: String,
        th: Option<String>,
        w: u32,
        h: u32,
        duration: Option<f64>,
        backup_urls: Vec<String>,
    ) -> Self {
        Self {
            duration,
            backup_urls,
            ..Self::base(MediaKind::Video, u, th, w, h)
        }
    }
    pub fn live_photo(i: String, v: String, th: Option<String>, w: u32, h: u32) -> Self {
        Self {
            video_url: Some(v),
            ..Self::base(MediaKind::LivePhoto, i, th, w, h)
        }
    }
    pub fn audio(
        u: String,
        th: Option<String>,
        duration: Option<f64>,
        backup_urls: Vec<String>,
    ) -> Self {
        Self {
            duration,
            backup_urls,
            ..Self::base(MediaKind::Audio, u, th, 0, 0)
        }
    }
}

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
    pub(crate) fn with_title(
        platform: PlatformId,
        id: String,
        title: String,
        content: String,
        raw_url: String,
        author: Option<String>,
        media: Vec<MediaItem>,
    ) -> Self {
        let kind = classify_media(&media);
        Self {
            platform,
            id,
            kind,
            title,
            content,
            raw_url,
            author,
            media,
        }
    }
    pub(crate) fn build(
        platform: PlatformId,
        id: String,
        content: String,
        raw_url: String,
        author: Option<String>,
        media: Vec<MediaItem>,
    ) -> Self {
        let title = crate::url::first_line(&content);
        Self::with_title(platform, id, title, content, raw_url, author, media)
    }

    pub fn name(&self) -> String {
        let src = if !self.title.trim().is_empty() {
            &self.title
        } else {
            &self.content
        };
        slugify(src, 50).unwrap_or_else(|| format!("{}_{}", self.platform.as_str(), self.id))
    }
}

pub(crate) fn classify_media(m: &[MediaItem]) -> PostKind {
    if m.is_empty() {
        PostKind::Text
    } else if m
        .iter()
        .all(|x| matches!(x.kind, MediaKind::Image | MediaKind::LivePhoto))
    {
        PostKind::Image
    } else if m.iter().all(|x| x.kind == MediaKind::Video) {
        PostKind::Video
    } else {
        PostKind::Mixed
    }
}

pub(crate) fn dedupe_media(media: &mut Vec<MediaItem>) {
    let mut w = 0;
    for r in 0..media.len() {
        if !media[..w]
            .iter()
            .any(|x| x.url == media[r].url && x.video_url == media[r].video_url)
        {
            media.swap(w, r);
            w += 1;
        }
    }
    media.truncate(w);
}

fn slugify(input: &str, max: usize) -> Option<String> {
    let (mut out, mut n, mut sep) = (String::with_capacity(input.len().min(max * 3)), 0, false);
    for ch in input.chars() {
        if n >= max {
            break;
        }
        if ch.is_alphanumeric() || ch == '_' {
            if sep && !out.is_empty() {
                out.push('-');
                n += 1;
                if n >= max {
                    break;
                }
            }
            out.push(ch);
            n += 1;
            sep = false;
        } else if !out.is_empty() {
            sep = true;
        }
    }
    let t = out.trim_matches('-').trim();
    (!t.is_empty()).then(|| t.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_and_post_name() {
        assert_eq!(slugify("第一行 标题!!", 50).as_deref(), Some("第一行-标题"));
        assert_eq!(
            (slugify("/..\\  ", 50), slugify("abcdef", 3).as_deref()),
            (None, Some("abc"))
        );
        let p = Post::build(
            PlatformId::Weibo,
            "ABC123".into(),
            "!!!".into(),
            "".into(),
            None,
            vec![],
        );
        assert_eq!(p.name(), "weibo_ABC123");
    }
}
