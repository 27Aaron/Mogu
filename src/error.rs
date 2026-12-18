use std::{fmt, path::PathBuf};

/// One failed resolution or download attempt in a fallback chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackAttempt {
    pub stage: String,
    pub message: String,
}

impl FallbackAttempt {
    pub fn new(stage: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            stage: stage.into(),
            message: message.into(),
        }
    }
}

fn format_fallback_attempts(attempts: &[FallbackAttempt]) -> String {
    let mut out = String::new();
    for attempt in attempts {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("  - ");
        out.push_str(&attempt.stage);
        out.push('：');
        out.push_str(&attempt.message);
    }
    out
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("設定錯誤：{0}")]
    Config(String),

    #[error("暫不支援這個連結")]
    UnsupportedUrl,

    #[error("不支援的內容類型：{0}")]
    UnsupportedContent(String),

    #[error("平台暫不可用：{0}")]
    PlatformUnavailable(String),

    #[error("解析憑證已失效，請更新登入資訊")]
    LoginRequired,

    #[error("內容不存在、已刪除或不可見")]
    NotFound,

    #[error("該影片暫時無法取得可用媒體位址")]
    MediaUnavailable,

    #[error("上游介面結構可能已經變化")]
    UpstreamChanged,

    #[error("上游請求過於頻繁，請稍後再試")]
    RateLimited,

    #[error("網路請求失敗：{0}")]
    Network(String),

    #[error("下載失敗：{0}")]
    Download(String),

    #[error("找不到外部工具：{tool}")]
    ExternalToolMissing { tool: &'static str },

    #[error("外部工具執行失敗：{0}")]
    ExternalToolFailed(String),

    #[error("所有解析途徑皆失敗：\n{}", format_fallback_attempts(.0))]
    FallbackExhausted(Vec<FallbackAttempt>),

    #[error("媒體檔案無效：{0}")]
    InvalidMedia(String),

    #[error("儲存操作失敗：{path}（{source}）")]
    Storage {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("終端機互動失敗：{0}")]
    Terminal(String),

    #[error("序列化失敗：{0}")]
    Serialization(serde_json::Error),

    #[error("任務已過期，請重新發送連結")]
    Expired,

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl fmt::Display for FallbackAttempt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}：{}", self.stage, self.message)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    #[test]
    fn storage_error_keeps_the_underlying_source() {
        let error = Error::Storage {
            path: PathBuf::from("/tmp/media"),
            source: std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        };

        assert!(error.to_string().contains("/tmp/media"));
        assert!(error.source().is_some());
    }
}
