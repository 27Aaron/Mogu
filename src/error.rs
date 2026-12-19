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
    #[error("{}", crate::i18n::tf("err.config", &[("msg", .0)]))]
    Config(String),

    #[error("{}", crate::i18n::t("err.unsupported_url"))]
    UnsupportedUrl,

    #[error("{}", crate::i18n::tf("err.unsupported_content", &[("msg", .0)]))]
    UnsupportedContent(String),

    #[error("{}", crate::i18n::tf("err.platform_unavailable", &[("msg", .0)]))]
    PlatformUnavailable(String),

    #[error("{}", crate::i18n::t("err.login_required"))]
    LoginRequired,

    #[error("{}", crate::i18n::t("err.not_found"))]
    NotFound,

    #[error("{}", crate::i18n::t("err.media_unavailable"))]
    MediaUnavailable,

    #[error("{}", crate::i18n::t("err.upstream_changed"))]
    UpstreamChanged,

    #[error("{}", crate::i18n::t("err.rate_limited"))]
    RateLimited,

    #[error("{}", crate::i18n::tf("err.network", &[("msg", .0)]))]
    Network(String),

    #[error("{}", crate::i18n::tf("err.download", &[("msg", .0)]))]
    Download(String),

    #[error("{}", crate::i18n::tf("err.external_tool_missing", &[("tool", .tool)]))]
    ExternalToolMissing { tool: &'static str },

    #[error("{}", crate::i18n::tf("err.external_tool_failed", &[("msg", .0)]))]
    ExternalToolFailed(String),

    #[error("{}", crate::i18n::tf("err.fallback_exhausted", &[("attempts", &format_fallback_attempts(.0))]))]
    FallbackExhausted(Vec<FallbackAttempt>),

    #[error("{}", crate::i18n::tf("err.invalid_media", &[("msg", .0)]))]
    InvalidMedia(String),

    #[error("{}", crate::i18n::tf("err.storage", &[("path", &.path.display().to_string()), ("source", &.source.to_string())]))]
    Storage {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{}", crate::i18n::tf("err.terminal", &[("msg", .0)]))]
    Terminal(String),

    #[error("{}", crate::i18n::tf("err.serialization", &[("msg", &.0.to_string())]))]
    Serialization(serde_json::Error),

    #[error("{}", crate::i18n::t("err.expired"))]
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
