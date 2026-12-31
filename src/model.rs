use std::{collections::HashSet, fmt};

use serde::{Deserialize, Serialize};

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
    pub(crate) const fn index(self) -> usize {
        self as usize
    }
    pub const fn as_str(self) -> &'static str {
        ["bilibili", "douyin", "twitter", "weibo"][self as usize]
    }
    pub const fn display_name(self) -> &'static str {
        ["哔哩哔哩", "抖音", "推特", "微博"][self as usize]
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
            audio_backup_urls: Vec::new(),
            thumb_url,
            width,
            height,
            duration: None,
            backup_urls: Vec::new(),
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
        d: Option<f64>,
        b: Vec<String>,
    ) -> Self {
        Self {
            duration: d,
            backup_urls: b,
            ..Self::base(MediaKind::Video, u, th, w, h)
        }
    }
    pub fn live_photo(i: String, v: String, th: Option<String>, w: u32, h: u32) -> Self {
        Self {
            video_url: Some(v),
            ..Self::base(MediaKind::LivePhoto, i, th, w, h)
        }
    }
    pub fn audio(u: String, th: Option<String>, d: Option<f64>, b: Vec<String>) -> Self {
        Self {
            duration: d,
            backup_urls: b,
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
    pub(crate) fn build(
        platform: PlatformId,
        id: String,
        content: String,
        raw_url: String,
        author: Option<String>,
        media: Vec<MediaItem>,
    ) -> Self {
        let (kind, title) = (classify_media(&media), crate::url::first_line(&content));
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
    if media.len() > 1 {
        let mut seen = HashSet::with_capacity(media.len());
        media.retain(|m| seen.insert((m.url.clone(), m.video_url.clone())));
    }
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
        assert_eq!(slugify("/..\\  ", 50), None);
        assert_eq!(slugify("abcdef", 3).as_deref(), Some("abc"));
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
