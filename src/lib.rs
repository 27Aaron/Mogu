//! Resolve supported social-media links and download their media.

pub mod auth;
pub mod error;
pub mod fallback;
pub mod hub;
pub mod i18n;
pub mod media;
pub mod model;
pub mod platforms;
pub mod url;

pub mod bilibili {
    pub use crate::platforms::bilibili::*;
}

pub mod douyin {
    pub use crate::platforms::douyin::*;
}

pub mod twitter {
    pub use crate::platforms::twitter::*;
}

pub mod weibo {
    pub use crate::platforms::weibo::*;
}

pub mod weixin_channels {
    pub use crate::platforms::weixin_channels::*;
}

pub use auth::{
    AuthRequirement, CookieCredential, CredentialStatus, PLATFORM_AUTH_SPECS, PlatformAuthSpec,
    QrLoginMode, QrPayload, QrPollStatus, assess_cookie_for_platform, cookie_value,
    platform_auth_spec, query_string_to_cookie_header, write_private_file,
};
pub use error::{Error, FallbackAttempt, Result};
pub use fallback::{FallbackStage, is_definitive_error, run_fallback};
pub use hub::{Mogu, MoguBuilder};
pub use i18n::{Locale, current_locale, init_locale_from_env, set_locale, t, tf};
pub use model::{
    ContentKind, MediaItem, MediaSource, MediaSourceKind, PlatformId, ResolvedPost, VideoCodec,
};
pub use platforms::bilibili::REVIEWED_BILIBILI_MEDIA_HOSTS;
pub use platforms::douyin::REVIEWED_DOUYIN_MEDIA_HOSTS;
pub use platforms::weibo::REVIEWED_WEIBO_MEDIA_HOSTS;
pub use platforms::weixin_channels::REVIEWED_WEIXIN_CHANNELS_MEDIA_HOSTS;
pub use platforms::{
    BilibiliResolver, DouyinResolver, PLATFORM_SPECS, Platform, PlatformResolver, PlatformSpec,
    ResolverOptions, TwitterResolver, WeiboResolver, WeixinChannelsResolver, platform_spec,
    validate_proxy_url,
};
