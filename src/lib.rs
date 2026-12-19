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

pub mod bangumi {
    pub use crate::platforms::bangumi::*;
}

pub mod bilibili {
    pub use crate::platforms::bilibili::*;
}

pub mod coolapk {
    pub use crate::platforms::coolapk::*;
}

pub mod douban {
    pub use crate::platforms::douban::*;
}

pub mod douyin {
    pub use crate::platforms::douyin::*;
}

pub mod facebook {
    pub use crate::platforms::facebook::*;
}

pub mod instagram {
    pub use crate::platforms::instagram::*;
}

pub mod jandan {
    pub use crate::platforms::jandan::*;
}

pub mod kuaishou {
    pub use crate::platforms::kuaishou::*;
}

pub mod medium {
    pub use crate::platforms::medium::*;
}

pub mod pipix {
    pub use crate::platforms::pipix::*;
}

pub mod snapchat {
    pub use crate::platforms::snapchat::*;
}

pub mod threads {
    pub use crate::platforms::threads::*;
}

pub mod tieba {
    pub use crate::platforms::tieba::*;
}

pub mod tiktok {
    pub use crate::platforms::tiktok::*;
}

pub mod toutiao {
    pub use crate::platforms::toutiao::*;
}

pub mod twitter {
    pub use crate::platforms::twitter::*;
}

pub mod weibo {
    pub use crate::platforms::weibo::*;
}

pub mod weixin_article {
    pub use crate::platforms::weixin_article::*;
}

pub mod weixin_channels {
    pub use crate::platforms::weixin_channels::*;
}

pub mod xhs {
    pub use crate::platforms::xhs::*;
}

pub mod xiaoheihe {
    pub use crate::platforms::xiaoheihe::*;
}

pub mod youtube {
    pub use crate::platforms::youtube::*;
}

pub mod zhihu {
    pub use crate::platforms::zhihu::*;
}

pub mod zuiyou {
    pub use crate::platforms::zuiyou::*;
}

pub use auth::{
    CookieCredential, CredentialStatus, PLATFORM_AUTH_SPECS, PlatformAuthSpec, QrLoginMode,
    QrPayload, QrPollStatus, assess_cookie_for_platform, cookie_value, platform_auth_spec,
    query_string_to_cookie_header, remove_dotenv_var, upsert_dotenv_var, write_private_file,
};
pub use error::{Error, FallbackAttempt, Result};
pub use fallback::{FallbackStage, is_definitive_error, run_fallback};
pub use hub::{Mogu, MoguBuilder};
pub use i18n::{Locale, current_locale, init_locale_from_env, set_locale, t, tf};
pub use model::{
    ContentKind, MediaItem, MediaSource, MediaSourceKind, PlatformId, ResolvedPost, VideoCodec,
};
pub use platforms::bilibili::REVIEWED_BILIBILI_MEDIA_HOSTS;
pub use platforms::coolapk::REVIEWED_COOLAPK_MEDIA_HOSTS;
pub use platforms::douyin::REVIEWED_DOUYIN_MEDIA_HOSTS;
pub use platforms::jandan::REVIEWED_JANDAN_MEDIA_HOSTS;
pub use platforms::pipix::REVIEWED_PIPIX_MEDIA_HOSTS;
pub use platforms::tieba::REVIEWED_TIEBA_MEDIA_HOSTS;
pub use platforms::toutiao::REVIEWED_TOUTIAO_MEDIA_HOSTS;
pub use platforms::weibo::REVIEWED_WEIBO_MEDIA_HOSTS;
pub use platforms::weixin_article::REVIEWED_WEIXIN_ARTICLE_MEDIA_HOSTS;
pub use platforms::weixin_channels::REVIEWED_WEIXIN_CHANNELS_MEDIA_HOSTS;
pub use platforms::zuiyou::REVIEWED_ZUIYOU_MEDIA_HOSTS;
pub use platforms::{
    BangumiResolver, BilibiliResolver, CoolapkResolver, DoubanResolver, DouyinResolver,
    FacebookResolver, InstagramResolver, JandanResolver, KuaishouResolver, MediumResolver,
    PLATFORM_SPECS, PipixResolver, Platform, PlatformResolver, PlatformSpec, ResolverOptions,
    SnapchatResolver, ThreadsResolver, TiebaResolver, TikTokResolver, ToutiaoResolver,
    TwitterResolver, WeiboResolver, WeixinArticleResolver, WeixinChannelsResolver, XhsResolver,
    XiaoheiheResolver, YouTubeResolver, ZhihuResolver, ZuiyouResolver, platform_spec,
    validate_proxy_url,
};
