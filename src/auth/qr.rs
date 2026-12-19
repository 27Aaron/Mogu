use std::fmt;

use crate::{PlatformId, auth::CookieCredential};

#[derive(Clone)]
pub enum QrPayload {
    Url(String),
    Jpeg(Vec<u8>),
    Png(Vec<u8>),
}

impl fmt::Debug for QrPayload {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Url(_) => formatter.write_str("QrPayload::Url(<redacted>)"),
            Self::Jpeg(bytes) => formatter
                .debug_tuple("QrPayload::Jpeg")
                .field(&bytes.len())
                .finish(),
            Self::Png(bytes) => formatter
                .debug_tuple("QrPayload::Png")
                .field(&bytes.len())
                .finish(),
        }
    }
}

#[derive(Clone)]
pub enum QrPollStatus {
    Pending,
    Scanned,
    Confirmed(CookieCredential),
    Expired,
    Cancelled,
}

impl fmt::Debug for QrPollStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pending => formatter.write_str("QrPollStatus::Pending"),
            Self::Scanned => formatter.write_str("QrPollStatus::Scanned"),
            Self::Confirmed(_) => formatter.write_str("QrPollStatus::Confirmed(<redacted>)"),
            Self::Expired => formatter.write_str("QrPollStatus::Expired"),
            Self::Cancelled => formatter.write_str("QrPollStatus::Cancelled"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrLoginMode {
    /// Uses the platform's own web QR login flow.
    Native,
    /// Uses the local one-time LAN QR bridge page to import cookies.
    BridgeOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthRequirement {
    /// Cannot resolve or download without login credentials.
    Required,
    /// Public content works without login; login unlocks higher quality,
    /// restricted posts, or better stability.
    Optional,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformAuthSpec {
    pub platform: PlatformId,
    pub env_var: &'static str,
    pub required_cookie_keys: &'static [&'static str],
    pub any_cookie_keys: &'static [&'static str],
    pub qr_mode: QrLoginMode,
    pub requirement: AuthRequirement,
    pub cookie_guide_key: &'static str,
    pub anonymous_note_key: &'static str,
}

impl PlatformAuthSpec {
    /// Returns the localized cookie acquisition guide in the active locale.
    pub fn cookie_guide(&self) -> &'static str {
        crate::i18n::t(self.cookie_guide_key)
    }

    /// Returns a concise localized note explaining what works without login
    /// and what logging in unlocks.
    pub fn anonymous_note(&self) -> &'static str {
        crate::i18n::t(self.anonymous_note_key)
    }
}

pub const PLATFORM_AUTH_SPECS: &[PlatformAuthSpec] = &[
    PlatformAuthSpec {
        platform: PlatformId::Bilibili,
        env_var: "BILIBILI_COOKIE",
        required_cookie_keys: &["SESSDATA"],
        any_cookie_keys: &[],
        qr_mode: QrLoginMode::Native,
        requirement: AuthRequirement::Optional,
        cookie_guide_key: "auth.guide.bilibili",
        anonymous_note_key: "auth.anon.bilibili",
    },
    PlatformAuthSpec {
        platform: PlatformId::Douban,
        env_var: "DOUBAN_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["dbcl2", "bid"],
        qr_mode: QrLoginMode::BridgeOnly,
        requirement: AuthRequirement::Optional,
        cookie_guide_key: "auth.guide.douban",
        anonymous_note_key: "auth.anon.douban",
    },
    PlatformAuthSpec {
        platform: PlatformId::Douyin,
        env_var: "DOUYIN_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["sessionid", "sessionid_ss", "ttwid"],
        qr_mode: QrLoginMode::BridgeOnly,
        requirement: AuthRequirement::Optional,
        cookie_guide_key: "auth.guide.douyin",
        anonymous_note_key: "auth.anon.douyin",
    },
    PlatformAuthSpec {
        platform: PlatformId::Instagram,
        env_var: "INSTAGRAM_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["sessionid", "ds_user_id", "csrftoken"],
        qr_mode: QrLoginMode::BridgeOnly,
        requirement: AuthRequirement::Optional,
        cookie_guide_key: "auth.guide.instagram",
        anonymous_note_key: "auth.anon.instagram",
    },
    PlatformAuthSpec {
        platform: PlatformId::Kuaishou,
        env_var: "KUAISHOU_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["did", "userId", "kuaishou.server.web_st"],
        qr_mode: QrLoginMode::BridgeOnly,
        requirement: AuthRequirement::Optional,
        cookie_guide_key: "auth.guide.kuaishou",
        anonymous_note_key: "auth.anon.kuaishou",
    },
    PlatformAuthSpec {
        platform: PlatformId::Threads,
        env_var: "THREADS_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["sessionid", "ds_user_id", "csrftoken"],
        qr_mode: QrLoginMode::BridgeOnly,
        requirement: AuthRequirement::Optional,
        cookie_guide_key: "auth.guide.threads",
        anonymous_note_key: "auth.anon.threads",
    },
    PlatformAuthSpec {
        platform: PlatformId::Tiktok,
        env_var: "TIKTOK_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["sessionid", "sessionid_ss", "tt_webid"],
        qr_mode: QrLoginMode::BridgeOnly,
        requirement: AuthRequirement::Optional,
        cookie_guide_key: "auth.guide.tiktok",
        anonymous_note_key: "auth.anon.tiktok",
    },
    PlatformAuthSpec {
        platform: PlatformId::Twitter,
        env_var: "TWITTER_COOKIE",
        required_cookie_keys: &["ct0", "auth_token"],
        any_cookie_keys: &[],
        qr_mode: QrLoginMode::BridgeOnly,
        requirement: AuthRequirement::Optional,
        cookie_guide_key: "auth.guide.twitter",
        anonymous_note_key: "auth.anon.twitter",
    },
    PlatformAuthSpec {
        platform: PlatformId::WeixinChannels,
        env_var: "YUANBAO_COOKIE",
        required_cookie_keys: &["hy_user"],
        any_cookie_keys: &["hy_token", "token"],
        qr_mode: QrLoginMode::Native,
        requirement: AuthRequirement::Required,
        cookie_guide_key: "auth.guide.weixin_channels",
        anonymous_note_key: "auth.anon.weixin_channels",
    },
    PlatformAuthSpec {
        platform: PlatformId::Xhs,
        env_var: "XHS_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["web_session", "a1"],
        qr_mode: QrLoginMode::BridgeOnly,
        requirement: AuthRequirement::Optional,
        cookie_guide_key: "auth.guide.xhs",
        anonymous_note_key: "auth.anon.xhs",
    },
    PlatformAuthSpec {
        platform: PlatformId::Youtube,
        env_var: "YOUTUBE_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["SID", "HSID", "SAPISID", "__Secure-3PSID"],
        qr_mode: QrLoginMode::BridgeOnly,
        requirement: AuthRequirement::Optional,
        cookie_guide_key: "auth.guide.youtube",
        anonymous_note_key: "auth.anon.youtube",
    },
    PlatformAuthSpec {
        platform: PlatformId::Zhihu,
        env_var: "ZHIHU_COOKIE",
        required_cookie_keys: &["d_c0"],
        any_cookie_keys: &[],
        qr_mode: QrLoginMode::BridgeOnly,
        requirement: AuthRequirement::Required,
        cookie_guide_key: "auth.guide.zhihu",
        anonymous_note_key: "auth.anon.zhihu",
    },
];

pub fn platform_auth_spec(platform: PlatformId) -> Option<&'static PlatformAuthSpec> {
    PLATFORM_AUTH_SPECS
        .iter()
        .find(|spec| spec.platform == platform)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_payload_and_poll_status_redact_secrets_in_debug() {
        let payload = QrPayload::Url("https://passport.example/qr?token=secret-token".into());
        assert!(!format!("{payload:?}").contains("secret-token"));

        let cred = CookieCredential::new("SESSDATA=top-secret").unwrap();
        let status = QrPollStatus::Confirmed(cred);
        assert!(!format!("{status:?}").contains("top-secret"));
    }

    #[test]
    fn auth_specs_lookup_existing_login_platforms() {
        let bili = platform_auth_spec(PlatformId::Bilibili).unwrap();
        assert_eq!(bili.env_var, "BILIBILI_COOKIE");
        assert_eq!(bili.qr_mode, QrLoginMode::Native);

        let wx = platform_auth_spec(PlatformId::WeixinChannels).unwrap();
        assert_eq!(wx.env_var, "YUANBAO_COOKIE");
        assert_eq!(wx.qr_mode, QrLoginMode::Native);
    }
}
