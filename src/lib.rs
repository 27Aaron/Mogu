//! Resolve supported social-media links and download their media.

pub mod auth;
pub mod error;
pub mod hub;
pub mod media;
pub mod model;
pub mod platforms;
pub mod url;

pub mod wechat {
    pub use crate::platforms::wechat::*;
}

pub mod douyin {
    pub use crate::platforms::douyin::*;
}

pub mod bilibili {
    pub use crate::platforms::bilibili::*;
}

pub mod wechat_article {
    pub use crate::platforms::wechat_article::*;
}

pub mod jandan {
    pub use crate::platforms::jandan::*;
}

pub use auth::{
    CookieCredential, CredentialStatus, cookie_value, query_string_to_cookie_header,
    remove_dotenv_var, upsert_dotenv_var,
};
pub use error::{Error, Result};
pub use hub::{Mogu, MoguBuilder};
pub use model::{
    ContentKind, MediaItem, MediaSource, MediaSourceKind, PlatformId, ResolvedPost, VideoCodec,
};
pub use platforms::bilibili::REVIEWED_BILIBILI_MEDIA_HOSTS;
pub use platforms::douyin::REVIEWED_DOUYIN_MEDIA_HOSTS;
pub use platforms::jandan::REVIEWED_JANDAN_MEDIA_HOSTS;
pub use platforms::wechat::REVIEWED_WECHAT_MEDIA_HOSTS;
pub use platforms::wechat_article::REVIEWED_WECHAT_ARTICLE_MEDIA_HOSTS;
pub use platforms::{
    BilibiliResolver, DouyinResolver, JandanResolver, PLATFORM_SPECS, Platform, PlatformResolver,
    PlatformSpec, WechatArticleResolver, WechatResolver, platform_spec,
};
