use std::path::PathBuf;

/// Errors returned by Prism.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("不支持的链接: {0}")]
    UnsupportedUrl(String),

    #[error("内容不存在、已删除或不可见")]
    NotFound,

    #[error("需要登录或 Cookie 已失效")]
    LoginRequired,

    #[error("内容不可用: {0}")]
    ContentUnavailable(String),

    #[error("没有可用的媒体地址")]
    MediaUnavailable,

    #[error("上游响应结构可能已变化")]
    UpstreamChanged,

    #[error("请求过于频繁，请稍后再试")]
    RateLimited,

    #[error("网络请求失败: {0}")]
    Network(String),

    #[error("下载失败: {0}")]
    Download(String),

    #[error("配置错误: {0}")]
    Config(String),

    #[error("存储失败 ({path}): {source}")]
    Storage {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("数据库错误: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("JSON 处理失败: {0}")]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
