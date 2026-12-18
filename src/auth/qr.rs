//! Shared terminal QR login types and platform credential metadata.

use std::fmt;

use crate::{PlatformId, auth::CookieCredential};

/// Payload rendered as a terminal QR code during interactive login.
#[derive(Clone)]
pub enum QrPayload {
    /// Target URL encoded directly into a QR matrix.
    Url(String),
    /// Upstream-rendered JPEG QR image bytes.
    Jpeg(Vec<u8>),
    /// Upstream-rendered PNG QR image bytes.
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

/// Polling state for a QR login session.
#[derive(Clone)]
pub enum QrPollStatus {
    /// Waiting for the user to scan the QR code.
    Pending,
    /// The QR code has been scanned; waiting for mobile confirmation.
    Scanned,
    /// Login succeeded and returned a validated cookie credential.
    Confirmed(CookieCredential),
    /// The QR code expired before confirmation.
    Expired,
    /// The user rejected the login on the mobile device.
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

/// How interactive QR login acquires credentials for a platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrLoginMode {
    /// Uses the platform's own web QR login and polling flow.
    Native,
    /// Uses the local one-time LAN QR bridge page to import cookies securely.
    BridgeOnly,
}

/// Static authentication contract for a platform that accepts or requires cookies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformAuthSpec {
    pub platform: PlatformId,
    pub env_var: &'static str,
    pub required_cookie_keys: &'static [&'static str],
    pub any_cookie_keys: &'static [&'static str],
    pub qr_mode: QrLoginMode,
    pub cookie_guide: &'static str,
}

pub const PLATFORM_AUTH_SPECS: &[PlatformAuthSpec] = &[
    PlatformAuthSpec {
        platform: PlatformId::Bilibili,
        env_var: "BILIBILI_COOKIE",
        required_cookie_keys: &["SESSDATA"],
        any_cookie_keys: &[],
        qr_mode: QrLoginMode::Native,
        cookie_guide: "從 bilibili.com 登入後的瀏覽器 Cookie 取得，需包含 SESSDATA",
    },
    PlatformAuthSpec {
        platform: PlatformId::Douban,
        env_var: "DOUBAN_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["dbcl2", "bid"],
        qr_mode: QrLoginMode::BridgeOnly,
        cookie_guide: "可選：從 douban.com 登入後的瀏覽器 Cookie 取得，建議包含 dbcl2",
    },
    PlatformAuthSpec {
        platform: PlatformId::Douyin,
        env_var: "DOUYIN_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["sessionid", "sessionid_ss", "ttwid"],
        qr_mode: QrLoginMode::BridgeOnly,
        cookie_guide: "從 douyin.com 登入後的瀏覽器 Cookie 取得，建議包含 sessionid 或 ttwid",
    },
    PlatformAuthSpec {
        platform: PlatformId::Instagram,
        env_var: "INSTAGRAM_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["sessionid", "ds_user_id", "csrftoken"],
        qr_mode: QrLoginMode::BridgeOnly,
        cookie_guide: "可選：從 instagram.com 登入後的瀏覽器 Cookie 取得，建議包含 sessionid",
    },
    PlatformAuthSpec {
        platform: PlatformId::Kuaishou,
        env_var: "KUAISHOU_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["did", "userId", "kuaishou.server.web_st"],
        qr_mode: QrLoginMode::BridgeOnly,
        cookie_guide: "可選：從 kuaishou.com 登入後的瀏覽器 Cookie 取得，建議包含 did",
    },
    PlatformAuthSpec {
        platform: PlatformId::Threads,
        env_var: "THREADS_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["sessionid", "ds_user_id", "csrftoken"],
        qr_mode: QrLoginMode::BridgeOnly,
        cookie_guide: "可選：從 threads.com 登入後的瀏覽器 Cookie 取得，用於登入牆內貼文",
    },
    PlatformAuthSpec {
        platform: PlatformId::Tiktok,
        env_var: "TIKTOK_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["sessionid", "sessionid_ss", "tt_webid"],
        qr_mode: QrLoginMode::BridgeOnly,
        cookie_guide: "可選：從 tiktok.com 登入後的瀏覽器 Cookie 取得，建議包含 sessionid",
    },
    PlatformAuthSpec {
        platform: PlatformId::Twitter,
        env_var: "TWITTER_COOKIE",
        required_cookie_keys: &["ct0", "auth_token"],
        any_cookie_keys: &[],
        qr_mode: QrLoginMode::BridgeOnly,
        cookie_guide: "可選：從 x.com 登入後的瀏覽器 Cookie 取得，需同時包含 ct0 與 auth_token",
    },
    PlatformAuthSpec {
        platform: PlatformId::WeixinChannels,
        env_var: "YUANBAO_COOKIE",
        required_cookie_keys: &["hy_user"],
        any_cookie_keys: &["hy_token", "token"],
        qr_mode: QrLoginMode::Native,
        cookie_guide: "需使用騰訊元寶（yuanbao.tencent.com）登入後的 Cookie，包含 hy_user 與 hy_token/token",
    },
    PlatformAuthSpec {
        platform: PlatformId::Xhs,
        env_var: "XHS_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["web_session", "a1"],
        qr_mode: QrLoginMode::BridgeOnly,
        cookie_guide: "可選：從 xiaohongshu.com 登入後的瀏覽器 Cookie 取得，建議包含 web_session 或 a1",
    },
    PlatformAuthSpec {
        platform: PlatformId::Youtube,
        env_var: "YOUTUBE_COOKIE",
        required_cookie_keys: &[],
        any_cookie_keys: &["SID", "HSID", "SAPISID", "__Secure-3PSID"],
        qr_mode: QrLoginMode::BridgeOnly,
        cookie_guide: "可選：從 youtube.com 登入後的瀏覽器 Cookie 取得，用於年齡限制或會員影片",
    },
    PlatformAuthSpec {
        platform: PlatformId::Zhihu,
        env_var: "ZHIHU_COOKIE",
        required_cookie_keys: &["d_c0"],
        any_cookie_keys: &[],
        qr_mode: QrLoginMode::BridgeOnly,
        cookie_guide: "從 zhihu.com 登入後的瀏覽器 Cookie 取得，需包含 d_c0（用於介面簽名）",
    },
];

/// Returns the authentication specification for a platform, if it supports login credentials.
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
