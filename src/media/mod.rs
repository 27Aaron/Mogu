//! Media download, validation, and probing utilities.

pub mod bmff;
pub mod downloader;
pub(crate) mod host;
pub mod probe;
pub mod ytdlp;

pub use bmff::{file_prefix_looks_like_bmff, looks_like_bmff, prefix_looks_like_bmff};
pub use downloader::{
    DEFAULT_REQUEST_TIMEOUT, DecryptFn, DownloadProgress, DownloadRequestIdentity, DownloadedMedia,
    MediaDownloader, enrich_missing_size_hints, enrich_missing_size_hints_with_proxy,
};
pub use probe::{MediaProbe, probe_media};
pub use ytdlp::{YtDlpConfig, YtDlpDownloadResult, YtDlpInfo};
