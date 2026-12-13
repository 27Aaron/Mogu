use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("配置错误：{0}")]
    Config(String),

    #[error("暂不支持这个链接")]
    UnsupportedUrl,

    #[error("平台暂不可用：{0}")]
    PlatformUnavailable(String),

    #[error("解析凭据已失效，请更新登录信息")]
    LoginRequired,

    #[error("内容不存在、已删除或不可见")]
    NotFound,

    #[error("该视频暂时无法取得可用媒体地址")]
    MediaUnavailable,

    #[error("上游接口结构可能已经变化")]
    UpstreamChanged,

    #[error("上游请求过于频繁，请稍后再试")]
    RateLimited,

    #[error("网络请求失败：{0}")]
    Network(String),

    #[error("下载失败：{0}")]
    Download(String),

    #[error("媒体文件无效：{0}")]
    InvalidMedia(String),

    #[error("存储操作失败：{path}（{source}）")]
    Storage {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("终端交互失败：{0}")]
    Terminal(String),

    #[error("序列化失败：{0}")]
    Serialization(serde_json::Error),

    #[error("任务已过期，请重新发送链接")]
    Expired,

    #[error(transparent)]
    Io(#[from] std::io::Error),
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
