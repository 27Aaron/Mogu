//! Sandboxed `yt-dlp` adapter: direct `Command` with `--` URL separation,
//! `0600` auto-deleted cookie files, and Unix process-group cleanup.

use std::{
    collections::VecDeque,
    ffi::OsString,
    fmt,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::Value;
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, BufReader},
    process::{Child, Command},
    time::timeout,
};
use url::Url;
use uuid::Uuid;

use crate::{Error, Result, media::DownloadProgress, model::VideoCodec};

const DEFAULT_YTDLP_BINARY: &str = "yt-dlp";
const YTDLP_BINARY_ENV: &str = "MOGU_YTDLP";
const DEFAULT_METADATA_TIMEOUT: Duration = Duration::from_secs(90);
const DEFAULT_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(900);
const MAX_YTDLP_JSON_BYTES: u64 = 16 * 1024 * 1024;
const MAX_YTDLP_STDERR_BYTES: u64 = 256 * 1024;
const PROGRESS_PREFIX: &str = "__MOGU_YTDLP_PROGRESS__";
const FILEPATH_PREFIX: &str = "__MOGU_YTDLP_FILEPATH__";
const PROGRESS_TEMPLATE: &str = "download:__MOGU_YTDLP_PROGRESS__%(progress.status)s\t%(progress.downloaded_bytes)s\t%(progress.total_bytes)s\t%(progress.total_bytes_estimate)s\t%(progress.fragment_index)s\t%(progress.fragment_count)s";
const MAX_STREAM_LINE_BYTES: usize = 64 * 1024;
const TAIL_MAX_LINES: usize = 80;
const TAIL_MAX_CHARS: usize = 4_096;

#[derive(Clone)]
pub struct YtDlpConfig {
    binary: PathBuf,
    metadata_timeout: Duration,
    download_timeout: Duration,
    proxy: Option<Url>,
    cookie_netscape: Option<String>,
    extra_args: Vec<String>,
}

impl fmt::Debug for YtDlpConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("YtDlpConfig")
            .field("binary", &self.binary)
            .field("metadata_timeout", &self.metadata_timeout)
            .field("download_timeout", &self.download_timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie_netscape.is_some())
            .field("extra_args", &self.extra_args)
            .finish()
    }
}

impl Default for YtDlpConfig {
    fn default() -> Self {
        let binary = std::env::var_os(YTDLP_BINARY_ENV)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_YTDLP_BINARY));
        Self {
            binary,
            metadata_timeout: DEFAULT_METADATA_TIMEOUT,
            download_timeout: DEFAULT_DOWNLOAD_TIMEOUT,
            proxy: None,
            cookie_netscape: None,
            extra_args: Vec::new(),
        }
    }
}

impl YtDlpConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_binary(mut self, binary: impl Into<PathBuf>) -> Self {
        self.binary = binary.into();
        self
    }

    pub fn with_metadata_timeout(mut self, timeout: Duration) -> Self {
        self.metadata_timeout = timeout;
        self
    }

    pub fn with_download_timeout(mut self, timeout: Duration) -> Self {
        self.download_timeout = timeout;
        self
    }

    pub fn with_proxy(mut self, proxy: Option<Url>) -> Self {
        self.proxy = proxy;
        self
    }

    pub fn with_cookie_header(mut self, cookie_header: Option<&str>, domain: &str) -> Self {
        self.cookie_netscape = cookie_header.and_then(|raw| to_netscape_cookie(raw, domain));
        self
    }

    pub fn with_extra_args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.extra_args = args.into_iter().map(Into::into).collect();
        self
    }
}

#[derive(Clone)]
pub struct YtDlpInfo {
    pub id: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub webpage_url: Option<Url>,
    pub thumbnail_url: Option<Url>,
    pub duration_secs: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub size_hint: Option<u64>,
    pub codec: VideoCodec,
    pub is_live: bool,
    pub is_audio_only: bool,
    pub ext: Option<String>,
}

impl fmt::Debug for YtDlpInfo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("YtDlpInfo")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("has_webpage_url", &self.webpage_url.is_some())
            .field("has_thumbnail", &self.thumbnail_url.is_some())
            .field("duration_secs", &self.duration_secs)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("size_hint", &self.size_hint)
            .field("codec", &self.codec)
            .field("is_live", &self.is_live)
            .field("is_audio_only", &self.is_audio_only)
            .field("ext", &self.ext)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YtDlpProgressLine {
    pub status: String,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub fragment_index: Option<u64>,
    pub fragment_count: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct YtDlpDownloadResult {
    pub path: PathBuf,
    pub bytes: u64,
}

struct TempSecretFile {
    path: PathBuf,
}

impl TempSecretFile {
    fn create(suffix: &str, content: &str) -> Result<Self> {
        let dir = std::env::temp_dir();
        let file_name = format!("mogu-{}{suffix}", Uuid::new_v4());
        let path = dir.join(file_name);

        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let mut file = options.open(&path).map_err(|source| Error::Storage {
            path: path.clone(),
            source,
        })?;
        use std::io::Write;
        if let Err(source) = file.write_all(content.as_bytes()) {
            let _ = std::fs::remove_file(&path);
            return Err(Error::Storage { path, source });
        }
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempSecretFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Converts a `Cookie` header into Netscape format, skipping control characters and malformed entries.
pub fn to_netscape_cookie(cookie_header: &str, domain: &str) -> Option<String> {
    let trimmed_domain = domain.trim().trim_start_matches('.');
    if trimmed_domain.is_empty()
        || trimmed_domain
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return None;
    }
    let normalized_domain = format!(".{trimmed_domain}");

    let raw = cookie_header
        .trim()
        .strip_prefix("Cookie:")
        .or_else(|| cookie_header.trim().strip_prefix("cookie:"))
        .unwrap_or(cookie_header)
        .trim();

    let mut lines = Vec::new();
    for pair in raw.split(';') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty()
            || value.is_empty()
            || name
                .bytes()
                .any(|b| b.is_ascii_control() || b == b'\t' || b == b'\r' || b == b'\n')
            || value
                .bytes()
                .any(|b| b.is_ascii_control() || b == b'\t' || b == b'\r' || b == b'\n')
        {
            continue;
        }
        lines.push(format!(
            "{normalized_domain}\tTRUE\t/\tTRUE\t0\t{name}\t{value}"
        ));
    }

    if lines.is_empty() {
        return None;
    }

    let mut output = String::from("# Netscape HTTP Cookie File\n");
    for line in lines {
        output.push_str(&line);
        output.push('\n');
    }
    Some(output)
}

/// Parses a single `yt-dlp` `--dump-single-json` payload into [`YtDlpInfo`].
pub fn parse_info_json(value: &Value) -> Result<YtDlpInfo> {
    let entry = if value.get("_type").and_then(Value::as_str) == Some("playlist") {
        value
            .get("entries")
            .and_then(Value::as_array)
            .and_then(|entries| entries.iter().find(|item| !item.is_null()))
            .ok_or(Error::MediaUnavailable)?
    } else {
        value
    };

    let id = entry
        .get("id")
        .and_then(|v| {
            v.as_str()
                .map(str::to_owned)
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        })
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .ok_or(Error::UpstreamChanged)?;

    let title = entry
        .get("title")
        .or_else(|| entry.get("fulltitle"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let description = entry
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let webpage_url = entry
        .get("webpage_url")
        .or_else(|| entry.get("original_url"))
        .and_then(Value::as_str)
        .and_then(parse_https_url);

    let thumbnail_url = entry
        .get("thumbnail")
        .and_then(Value::as_str)
        .and_then(parse_https_url)
        .or_else(|| {
            entry
                .get("thumbnails")
                .and_then(Value::as_array)
                .and_then(|thumbs| {
                    thumbs
                        .iter()
                        .rev()
                        .filter_map(|item| item.get("url").and_then(Value::as_str))
                        .find_map(parse_https_url)
                })
        });

    let duration_secs = entry
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|secs| secs.is_finite() && *secs > 0.0)
        .map(|secs| secs.round() as u64);

    let width = entry
        .get("width")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);
    let height = entry
        .get("height")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0);

    let size_hint = entry
        .get("filesize")
        .or_else(|| entry.get("filesize_approx"))
        .and_then(Value::as_u64)
        .filter(|v| *v > 0);

    let vcodec = entry
        .get("vcodec")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let acodec = entry
        .get("acodec")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();

    let is_audio_only = vcodec == "none" && !acodec.is_empty() && acodec != "none";
    let codec = if vcodec.starts_with("avc") || vcodec.contains("h264") {
        VideoCodec::H264
    } else if vcodec.starts_with("hev") || vcodec.starts_with("hvc") || vcodec.contains("h265") {
        VideoCodec::H265
    } else {
        VideoCodec::Unknown
    };

    let is_live = entry.get("is_live").and_then(Value::as_bool) == Some(true)
        || matches!(
            entry.get("live_status").and_then(Value::as_str),
            Some("is_live" | "is_upcoming")
        );

    let ext = entry
        .get("ext")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Ok(YtDlpInfo {
        id,
        title,
        description,
        webpage_url,
        thumbnail_url,
        duration_secs,
        width,
        height,
        size_hint,
        codec,
        is_live,
        is_audio_only,
        ext,
    })
}

pub async fn fetch_info(url: &Url, config: &YtDlpConfig) -> Result<YtDlpInfo> {
    let raw = fetch_info_json(url, config).await?;
    parse_info_json(&raw)
}

pub async fn fetch_info_json(url: &Url, config: &YtDlpConfig) -> Result<Value> {
    if !matches!(url.scheme(), "https" | "http") {
        return Err(Error::UnsupportedUrl);
    }
    validate_ytdlp_proxy(config.proxy.as_ref())?;
    let cookie_file = match config.cookie_netscape.as_deref() {
        Some(content) => Some(TempSecretFile::create(".cookies.txt", content)?),
        None => None,
    };
    let proxy_file = create_proxy_config_file(config.proxy.as_ref())?;

    let mut command = build_base_command(config, cookie_file.as_ref(), proxy_file.as_ref());
    command
        .arg("--dump-single-json")
        .arg("--no-playlist")
        .arg("--no-warnings")
        .arg("--skip-download")
        .arg("--")
        .arg(url.as_str())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let mut child = ChildGroupGuard::new(spawn_child(command)?);
    let stdout = child.child_mut().stdout.take();
    let stderr = child.child_mut().stderr.take();

    let out_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(reader) = stdout {
            let mut limited = tokio::io::AsyncReadExt::take(reader, MAX_YTDLP_JSON_BYTES + 1);
            let _ = tokio::io::AsyncReadExt::read_to_end(&mut limited, &mut buf).await;
        }
        buf
    });
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(reader) = stderr {
            let mut limited = tokio::io::AsyncReadExt::take(reader, MAX_YTDLP_STDERR_BYTES);
            let _ = tokio::io::AsyncReadExt::read_to_end(&mut limited, &mut buf).await;
        }
        buf
    });
    let out_abort = out_task.abort_handle();
    let err_abort = err_task.abort_handle();

    let wait_future = async {
        let status = child.child_mut().wait().await.map_err(|error| {
            Error::ExternalToolFailed(crate::i18n::tf(
                "media.ytdlp.wait_failed",
                &[("error", &error.to_string())],
            ))
        })?;
        child.disarm();
        let out_bytes = out_task.await.unwrap_or_default();
        let err_bytes = err_task.await.unwrap_or_default();
        Ok::<_, Error>((status, out_bytes, err_bytes))
    };

    let (status, out_bytes, err_bytes) = match timeout(config.metadata_timeout, wait_future).await {
        Ok(result) => result?,
        Err(_) => {
            terminate_child_group(&mut child).await;
            out_abort.abort();
            err_abort.abort();
            return Err(Error::Network(
                crate::i18n::t("media.ytdlp.resolve_timeout").into(),
            ));
        }
    };

    drop(cookie_file);
    drop(proxy_file);

    if out_bytes.len() as u64 > MAX_YTDLP_JSON_BYTES {
        return Err(Error::UpstreamChanged);
    }

    let stdout_text = String::from_utf8_lossy(&out_bytes);
    let stderr_text = String::from_utf8_lossy(&err_bytes);

    if !status.success() {
        return Err(classify_ytdlp_failure(
            status.code(),
            &stdout_text,
            &stderr_text,
        ));
    }

    extract_json_object(&stdout_text)
}

pub async fn download_media<F>(
    url: &Url,
    output_dir: &Path,
    stem: &str,
    config: &YtDlpConfig,
    mut on_progress: F,
) -> Result<YtDlpDownloadResult>
where
    F: FnMut(DownloadProgress),
{
    if !matches!(url.scheme(), "https" | "http") {
        return Err(Error::UnsupportedUrl);
    }
    validate_ytdlp_proxy(config.proxy.as_ref())?;
    tokio::fs::create_dir_all(output_dir)
        .await
        .map_err(|source| Error::Storage {
            path: output_dir.to_path_buf(),
            source,
        })?;
    let canonical_output_dir = tokio::fs::canonicalize(output_dir)
        .await
        .map_err(|source| Error::Storage {
            path: output_dir.to_path_buf(),
            source,
        })?;

    let safe_stem = crate::model::sanitize_filename_component(stem);
    let safe_stem = if safe_stem.is_empty() {
        "media".to_owned()
    } else {
        safe_stem
    };

    // Pass an explicit `home:` prefix with the canonical directory so relative
    // directories (like `./downloads`), `%`, and `:` never misparse in `-P`.
    let mut home_path_arg = OsString::from("home:");
    home_path_arg.push(&canonical_output_dir);
    let output_template = format!("{safe_stem}.%(ext)s");
    let cookie_file = match config.cookie_netscape.as_deref() {
        Some(content) => Some(TempSecretFile::create(".cookies.txt", content)?),
        None => None,
    };
    let proxy_file = create_proxy_config_file(config.proxy.as_ref())?;

    let mut command = build_base_command(config, cookie_file.as_ref(), proxy_file.as_ref());
    command
        .arg("--no-playlist")
        .arg("--no-warnings")
        .arg("--newline")
        .arg("--progress-template")
        .arg(PROGRESS_TEMPLATE)
        .arg("--print")
        .arg(format!("after_move:{FILEPATH_PREFIX}%(filepath)s"))
        .arg("-P")
        .arg(&home_path_arg)
        .arg("-o")
        .arg(&output_template)
        .arg("--")
        .arg(url.as_str())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let mut child = ChildGroupGuard::new(spawn_child(command)?);
    let stdout = child.child_mut().stdout.take();
    let stderr = child.child_mut().stderr.take();

    let mut stdout_tail = VecDeque::with_capacity(TAIL_MAX_LINES);
    let mut stderr_tail = VecDeque::with_capacity(TAIL_MAX_LINES);
    let mut reported_filepath: Option<PathBuf> = None;

    let run_future = async {
        let mut out_reader = stdout.map(BufReader::new);
        let mut err_reader = stderr.map(BufReader::new);
        let mut out_buf = Vec::new();
        let mut err_buf = Vec::new();

        loop {
            match (&mut out_reader, &mut err_reader) {
                (Some(out_r), Some(err_r)) => {
                    tokio::select! {
                        line = read_bounded_line(out_r, &mut out_buf, MAX_STREAM_LINE_BYTES) => {
                            match line {
                                Ok(Some(text)) => {
                                    handle_stream_line(
                                        &text,
                                        true,
                                        &mut stdout_tail,
                                        &mut reported_filepath,
                                        &mut on_progress,
                                    );
                                }
                                Ok(None) | Err(_) => {
                                    out_reader = None;
                                }
                            }
                        }
                        line = read_bounded_line(err_r, &mut err_buf, MAX_STREAM_LINE_BYTES) => {
                            match line {
                                Ok(Some(text)) => {
                                    handle_stream_line(
                                        &text,
                                        false,
                                        &mut stderr_tail,
                                        &mut reported_filepath,
                                        &mut on_progress,
                                    );
                                }
                                Ok(None) | Err(_) => {
                                    err_reader = None;
                                }
                            }
                        }
                    }
                }
                (Some(out_r), None) => {
                    match read_bounded_line(out_r, &mut out_buf, MAX_STREAM_LINE_BYTES).await {
                        Ok(Some(text)) => {
                            handle_stream_line(
                                &text,
                                true,
                                &mut stdout_tail,
                                &mut reported_filepath,
                                &mut on_progress,
                            );
                        }
                        Ok(None) | Err(_) => {
                            out_reader = None;
                        }
                    }
                }
                (None, Some(err_r)) => {
                    match read_bounded_line(err_r, &mut err_buf, MAX_STREAM_LINE_BYTES).await {
                        Ok(Some(text)) => {
                            handle_stream_line(
                                &text,
                                false,
                                &mut stderr_tail,
                                &mut reported_filepath,
                                &mut on_progress,
                            );
                        }
                        Ok(None) | Err(_) => {
                            err_reader = None;
                        }
                    }
                }
                (None, None) => break,
            }
        }

        let status = child.child_mut().wait().await.map_err(|error| {
            Error::ExternalToolFailed(crate::i18n::tf(
                "media.ytdlp.wait_failed",
                &[("error", &error.to_string())],
            ))
        })?;
        child.disarm();
        Ok::<_, Error>(status)
    };

    let status = match timeout(config.download_timeout, run_future).await {
        Ok(result) => result?,
        Err(_) => {
            terminate_child_group(&mut child).await;
            return Err(Error::Network(
                crate::i18n::t("media.ytdlp.download_timeout").into(),
            ));
        }
    };

    drop(cookie_file);
    drop(proxy_file);

    if !status.success() {
        let out_summary = format_tail(&stdout_tail);
        let err_summary = format_tail(&stderr_tail);
        return Err(classify_ytdlp_failure(
            status.code(),
            &out_summary,
            &err_summary,
        ));
    }

    let raw_path = reported_filepath.ok_or_else(|| {
        Error::ExternalToolFailed(crate::i18n::t("media.ytdlp.missing_output_path").into())
    })?;
    let path = verify_output_contained(&canonical_output_dir, raw_path).await?;
    let metadata = tokio::fs::symlink_metadata(&path)
        .await
        .map_err(|source| Error::Storage {
            path: path.clone(),
            source,
        })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(Error::ExternalToolFailed(
            crate::i18n::t("media.ytdlp.output_not_regular").into(),
        ));
    }

    Ok(YtDlpDownloadResult {
        path,
        bytes: metadata.len(),
    })
}

async fn verify_output_contained(output_dir: &Path, reported: PathBuf) -> Result<PathBuf> {
    let candidate = if reported.is_absolute() {
        reported
    } else {
        output_dir.join(reported)
    };
    let canonical_dir = tokio::fs::canonicalize(output_dir)
        .await
        .map_err(|source| Error::Storage {
            path: output_dir.to_path_buf(),
            source,
        })?;
    let canonical_file = tokio::fs::canonicalize(&candidate)
        .await
        .map_err(|source| Error::Storage {
            path: candidate.clone(),
            source,
        })?;
    if !canonical_file.starts_with(&canonical_dir) {
        return Err(Error::ExternalToolFailed(
            crate::i18n::t("media.ytdlp.output_outside_dir").into(),
        ));
    }
    Ok(candidate)
}

pub fn parse_progress_line(line: &str) -> Option<YtDlpProgressLine> {
    let idx = line.find(PROGRESS_PREFIX)?;
    let payload = line[idx + PROGRESS_PREFIX.len()..].trim();
    let fields: Vec<&str> = payload.split('\t').collect();
    if fields.len() < 6 {
        return None;
    }
    let status = fields[0].trim().to_owned();
    let downloaded_bytes = parse_optional_u64(fields[1]);
    let total = parse_optional_u64(fields[2]).or_else(|| parse_optional_u64(fields[3]));
    let fragment_index = parse_optional_u64(fields[4]);
    let fragment_count = parse_optional_u64(fields[5]);
    Some(YtDlpProgressLine {
        status,
        downloaded_bytes,
        total_bytes: total,
        fragment_index,
        fragment_count,
    })
}

fn handle_stream_line<F>(
    line: &str,
    is_stdout: bool,
    tail: &mut VecDeque<String>,
    reported_filepath: &mut Option<PathBuf>,
    on_progress: &mut F,
) where
    F: FnMut(DownloadProgress),
{
    if let Some(progress) = parse_progress_line(line) {
        let downloaded = progress.downloaded_bytes.unwrap_or(0);
        if let Some(total) = progress.total_bytes.filter(|v| *v > 0) {
            let percent = ((downloaded.saturating_mul(100)) / total).min(100) as u8;
            on_progress(DownloadProgress {
                downloaded_bytes: downloaded,
                total_bytes: total,
                percent,
            });
        } else if let (Some(idx), Some(count)) = (progress.fragment_index, progress.fragment_count)
            && count > 0
        {
            let percent = ((idx.saturating_mul(100)) / count).min(100) as u8;
            on_progress(DownloadProgress {
                downloaded_bytes: idx,
                total_bytes: count,
                percent,
            });
        }
        return;
    }

    let trimmed = line.trim();
    if is_stdout && let Some(reported) = trimmed.strip_prefix(FILEPATH_PREFIX) {
        let reported = reported.trim();
        if !reported.is_empty() {
            *reported_filepath = Some(PathBuf::from(reported));
        }
    }

    // Sanitize before truncating from the front so truncation cannot slice off
    // a URL scheme or auth header name and leak the trailing secret.
    let safe_line = sanitize_tool_error_detail(line);
    if tail.len() == TAIL_MAX_LINES {
        tail.pop_front();
    }
    tail.push_back(truncate_tail(&safe_line, TAIL_MAX_CHARS));
}

/// Reads one newline-delimited line without unbounded buffering, draining any
/// excess bytes beyond `max_bytes` until `\n` and decoding lossily as UTF-8.
async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    buf.clear();
    let mut saw_any = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            break;
        }
        saw_any = true;
        if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
            let take = newline_pos.min(max_bytes.saturating_sub(buf.len()));
            buf.extend_from_slice(&available[..take]);
            reader.consume(newline_pos + 1);
            break;
        }
        let available_len = available.len();
        let take = available_len.min(max_bytes.saturating_sub(buf.len()));
        buf.extend_from_slice(&available[..take]);
        reader.consume(available_len);
    }
    if !saw_any {
        return Ok(None);
    }
    while buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Ok(Some(String::from_utf8_lossy(buf).into_owned()))
}

fn validate_ytdlp_proxy(proxy: Option<&Url>) -> Result<()> {
    let Some(proxy) = proxy else {
        return Ok(());
    };
    if !matches!(
        proxy.scheme(),
        "http" | "https" | "socks4" | "socks5" | "socks5h"
    ) || proxy.host_str().is_none()
    {
        return Err(Error::Config(
            crate::i18n::t("media.ytdlp.proxy_invalid_chars").into(),
        ));
    }
    if proxy
        .as_str()
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(Error::Config(
            crate::i18n::t("media.ytdlp.proxy_invalid_chars").into(),
        ));
    }
    Ok(())
}

fn create_proxy_config_file(proxy: Option<&Url>) -> Result<Option<TempSecretFile>> {
    let Some(proxy) = proxy else {
        return Ok(None);
    };
    validate_ytdlp_proxy(Some(proxy))?;
    if proxy.username().is_empty() && proxy.password().is_none() {
        return Ok(None);
    }
    let raw = proxy.as_str();
    // Single-quote for Python `shlex.split(comments=True)` so `'` or `#` in
    // proxy credentials never breaks or truncates `--proxy`.
    let quoted = format!("'{}'", raw.replace('\'', "'\\''"));
    Ok(Some(TempSecretFile::create(
        ".proxy.conf",
        &format!("--proxy {quoted}\n"),
    )?))
}

fn build_base_command(
    config: &YtDlpConfig,
    cookie_file: Option<&TempSecretFile>,
    proxy_file: Option<&TempSecretFile>,
) -> Command {
    let mut command = Command::new(&config.binary);
    command.kill_on_drop(true);
    #[cfg(unix)]
    {
        command.process_group(0);
    }
    command.arg("--ignore-config");
    for arg in &config.extra_args {
        command.arg(arg);
    }
    if let Some(proxy_conf) = proxy_file {
        command.arg("--config-locations").arg(proxy_conf.path());
    } else if let Some(proxy) = &config.proxy {
        command.arg("--proxy").arg(proxy.as_str());
    } else {
        // Prevent yt-dlp from silently inheriting ambient HTTP_PROXY/HTTPS_PROXY.
        command.arg("--proxy").arg("");
    }
    if let Some(cookie) = cookie_file {
        command.arg("--cookies").arg(cookie.path());
    }
    command
}

fn spawn_child(mut command: Command) -> Result<Child> {
    command.spawn().map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            Error::ExternalToolMissing { tool: "yt-dlp" }
        } else {
            Error::ExternalToolFailed(crate::i18n::tf(
                "media.ytdlp.spawn_failed",
                &[("error", &error.to_string())],
            ))
        }
    })
}

/// Ensures the spawned `yt-dlp` process group (including grandchild `ffmpeg`
/// workers) is terminated even when the surrounding future is cancelled.
struct ChildGroupGuard {
    child: Child,
    #[cfg(unix)]
    pgid: Option<i32>,
    active: bool,
}

impl ChildGroupGuard {
    fn new(child: Child) -> Self {
        #[cfg(unix)]
        let pgid = child.id().and_then(|pid| i32::try_from(pid).ok());
        Self {
            child,
            #[cfg(unix)]
            pgid,
            active: true,
        }
    }

    fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for ChildGroupGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            // SAFETY: `killpg` takes scalar integers; `pgid` is this child's own
            // process group created via `process_group(0)` in `build_base_command`.
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
        let _ = self.child.start_kill();
    }
}

async fn terminate_child_group(guard: &mut ChildGroupGuard) {
    #[cfg(unix)]
    if let Some(pgid) = guard.pgid {
        // SAFETY: `killpg` takes scalar integers only; `pgid` is this child's
        // process group (`build_base_command`).
        unsafe {
            libc::killpg(pgid, libc::SIGTERM);
        }
        let exited = timeout(Duration::from_secs(2), guard.child.wait())
            .await
            .is_ok();
        // Always SIGKILL the process group so grandchild workers (e.g. ffmpeg)
        // cannot survive after yt-dlp itself exits on SIGTERM.
        unsafe {
            libc::killpg(pgid, libc::SIGKILL);
        }
        if exited {
            guard.disarm();
            return;
        }
    }
    let _ = guard.child.kill().await;
    let _ = guard.child.wait().await;
    guard.disarm();
}

fn classify_ytdlp_failure(status_code: Option<i32>, stdout: &str, stderr: &str) -> Error {
    let probe_text = if !stderr.trim().is_empty() {
        stderr.trim()
    } else {
        stdout.trim()
    };
    let lower = probe_text.to_ascii_lowercase();
    if lower.contains("sign in to confirm")
        || lower.contains("login required")
        || lower.contains("cookies are required")
        || lower.contains("members-only")
        || lower.contains("private video")
    {
        return Error::LoginRequired;
    }
    if lower.contains("video unavailable")
        || lower.contains("has been removed")
        || lower.contains("http error 404")
        || lower.contains("does not exist")
    {
        return Error::NotFound;
    }
    if lower.contains("http error 429") || lower.contains("too many requests") {
        return Error::RateLimited;
    }
    if lower.contains("live event will begin") || lower.contains("is live") {
        return Error::UnsupportedContent(crate::i18n::t("media.ytdlp.live_unsupported").into());
    }
    // Never embed raw stdout (which may contain partial JSON with signed media URLs);
    // sanitize stderr so proxy credentials and signed URLs never leak into errors.
    let sanitized = sanitize_tool_error_detail(stderr.trim());
    let detail = truncate_tail(&sanitized, TAIL_MAX_CHARS);
    let code_text = status_code
        .map(|c| format!(" (exit {c})"))
        .unwrap_or_default();
    let detail_text = if detail.is_empty() {
        crate::i18n::t("media.ytdlp.unknown_error")
    } else {
        &detail
    };
    Error::ExternalToolFailed(crate::i18n::tf(
        "media.ytdlp.failed",
        &[("code", &code_text), ("detail", detail_text)],
    ))
}

fn sanitize_tool_error_detail(raw: &str) -> String {
    static URL_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static SECRET_HEADER_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let url_re = URL_RE.get_or_init(|| {
        regex::Regex::new(r#"(?i)\b(?:https?|socks4a?|socks5h?)://[^\s'"<>\]\)]+"#)
            .expect("constant URL redaction regex must compile")
    });
    let header_re = SECRET_HEADER_RE.get_or_init(|| {
        regex::Regex::new(
            r#"(?im)['"]?\b(cookie|authorization|proxy-authorization)\b['"]?\s*:\s*[^\r\n]+"#,
        )
        .expect("constant header redaction regex must compile")
    });
    let redacted_urls = url_re.replace_all(raw, |caps: &regex::Captures<'_>| {
        let matched = caps.get(0).map_or("", |m| m.as_str());
        match Url::parse(matched) {
            Ok(url) => match url.host_str() {
                Some(host) => format!("{}://{host}/<redacted>", url.scheme()),
                None => "<redacted-url>".to_owned(),
            },
            Err(_) => "<redacted-url>".to_owned(),
        }
    });
    header_re
        .replace_all(&redacted_urls, "$1: <redacted>")
        .into_owned()
}

fn extract_json_object(stdout: &str) -> Result<Value> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Err(Error::ExternalToolFailed(
            crate::i18n::t("media.ytdlp.no_json").into(),
        ));
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Ok(value);
    }
    let start = trimmed.find('{').ok_or(Error::UpstreamChanged)?;
    let end = trimmed.rfind('}').ok_or(Error::UpstreamChanged)?;
    if end <= start {
        return Err(Error::UpstreamChanged);
    }
    serde_json::from_str(&trimmed[start..=end]).map_err(|_| Error::UpstreamChanged)
}

fn parse_https_url(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    (url.scheme() == "https").then_some(url)
}

fn parse_optional_u64(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || matches!(trimmed, "NA" | "None" | "none" | "null") {
        return None;
    }
    if let Ok(value) = trimmed.parse::<u64>() {
        return Some(value);
    }
    trimmed
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v.round() as u64)
}

fn format_tail(tail: &VecDeque<String>) -> String {
    let joined = tail.iter().cloned().collect::<Vec<_>>().join("\n");
    truncate_tail(&joined, TAIL_MAX_CHARS)
}

fn truncate_tail(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    text.chars().skip(count - max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_cookie_header_to_netscape_and_skips_injection() {
        let netscape = to_netscape_cookie(
            "Cookie: SID=abc123; HSID=def\r\nEvil; APISID=xyz789; badentry",
            "youtube.com",
        )
        .expect("netscape cookie");
        assert!(netscape.starts_with("# Netscape HTTP Cookie File\n"));
        assert!(netscape.contains(".youtube.com\tTRUE\t/\tTRUE\t0\tSID\tabc123\n"));
        assert!(netscape.contains(".youtube.com\tTRUE\t/\tTRUE\t0\tAPISID\txyz789\n"));
        assert!(!netscape.contains("Evil"));
        assert!(!netscape.contains("badentry"));
    }

    #[test]
    fn config_debug_redacts_proxy_and_cookie() {
        let cfg = YtDlpConfig::new()
            .with_proxy(Some(
                Url::parse("http://user:secret@127.0.0.1:7890").unwrap(),
            ))
            .with_cookie_header(Some("SID=top-secret-token"), "youtube.com");
        let debug = format!("{cfg:?}");
        assert!(!debug.contains("secret"));
        assert!(!debug.contains("top-secret-token"));
        assert!(debug.contains("has_proxy: true"));
        assert!(debug.contains("has_cookie: true"));
    }

    #[test]
    fn parses_progress_template_lines() {
        let line = "__MOGU_YTDLP_PROGRESS__downloading\t1048576\tNA\t2097152\t3\t10";
        let parsed = parse_progress_line(line).expect("progress");
        assert_eq!(parsed.status, "downloading");
        assert_eq!(parsed.downloaded_bytes, Some(1_048_576));
        assert_eq!(parsed.total_bytes, Some(2_097_152));
        assert_eq!(parsed.fragment_index, Some(3));
        assert_eq!(parsed.fragment_count, Some(10));
    }

    #[test]
    fn parses_ytdlp_info_json_and_detects_live_and_audio() {
        let sample = serde_json::json!({
            "id": "dQw4w9WgXcQ",
            "title": "Sample Video",
            "description": "Line 1\nLine 2",
            "webpage_url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "thumbnail": "https://i.ytimg.com/vi/dQw4w9WgXcQ/maxresdefault.jpg",
            "duration": 212.4,
            "width": 1920,
            "height": 1080,
            "filesize_approx": 15000000,
            "vcodec": "avc1.640028",
            "acodec": "mp4a.40.2",
            "is_live": false,
            "ext": "mp4"
        });
        let info = parse_info_json(&sample).expect("info");
        assert_eq!(info.id, "dQw4w9WgXcQ");
        assert_eq!(info.title.as_deref(), Some("Sample Video"));
        assert_eq!(info.duration_secs, Some(212));
        assert_eq!(info.width, Some(1920));
        assert_eq!(info.height, Some(1080));
        assert_eq!(info.codec, VideoCodec::H264);
        assert!(!info.is_live);
        assert!(!info.is_audio_only);

        let live = serde_json::json!({
            "id": "live123",
            "live_status": "is_live"
        });
        assert!(parse_info_json(&live).expect("live").is_live);
    }

    #[test]
    fn temp_secret_file_uses_0600_and_cleans_up_on_drop() {
        let saved_path = {
            let temp = TempSecretFile::create(".cookies.txt", "secret").expect("temp file");
            let path = temp.path().to_path_buf();
            assert!(path.exists());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
            path
        };
        assert!(!saved_path.exists());
    }

    #[tokio::test]
    async fn missing_binary_returns_typed_external_tool_missing() {
        let cfg = YtDlpConfig::new().with_binary("/nonexistent/path/to/mogu-fake-yt-dlp");
        let url = Url::parse("https://www.youtube.com/watch?v=dQw4w9WgXcQ").unwrap();
        let err = fetch_info(&url, &cfg).await.expect_err("missing binary");
        assert!(matches!(
            err,
            Error::ExternalToolMissing { tool: "yt-dlp", .. }
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn invokes_binary_with_double_dash_separator_and_parses_json() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("mogu-ytdlp-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-yt-dlp.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nseen_sep=0\nfor arg in \"$@\"; do\n  if [ \"$arg\" = \"--\" ]; then seen_sep=1; fi\ndone\nif [ \"$seen_sep\" -ne 1 ]; then echo \"missing --\" >&2; exit 2; fi\necho '{\"id\":\"abc123\",\"title\":\"Fake OK\",\"width\":1280,\"height\":720,\"duration\":42}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cfg = YtDlpConfig::new().with_binary(&script);
        let url = Url::parse("https://www.youtube.com/watch?v=abc123").unwrap();
        let info = fetch_info(&url, &cfg).await.expect("fake yt-dlp");
        assert_eq!(info.id, "abc123");
        assert_eq!(info.title.as_deref(), Some("Fake OK"));
        assert_eq!(info.duration_secs, Some(42));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn classify_failure_redacts_urls_credentials_and_stdout() {
        let err = classify_ytdlp_failure(
            Some(1),
            r#"{"url":"https://cdn.example/video.mp4?sig=topsecret"}"#,
            "ERROR: proxy http://alice:hunter2@proxy.example:8080 failed for https://rr1.googlevideo.com/videoplayback?expire=1&sig=signedtoken\nCookie: SID=leaked_cookie",
        );
        let msg = err.to_string();
        assert!(!msg.contains("hunter2"));
        assert!(!msg.contains("alice"));
        assert!(!msg.contains("signedtoken"));
        assert!(!msg.contains("topsecret"));
        assert!(!msg.contains("leaked_cookie"));
        assert!(msg.contains("http://proxy.example/<redacted>"));
        assert!(msg.contains("https://rr1.googlevideo.com/<redacted>"));

        let stdout_only = classify_ytdlp_failure(
            Some(1),
            r#"{"url":"https://cdn.example/video.mp4?sig=topsecret"}"#,
            "",
        );
        assert!(!stdout_only.to_string().contains("topsecret"));
    }

    #[test]
    fn base_command_ignores_external_configs_and_hides_proxy_credentials() {
        let cfg = YtDlpConfig::new().with_proxy(Some(
            Url::parse("http://alice:hunter2@127.0.0.1:7890").unwrap(),
        ));
        let proxy_file = create_proxy_config_file(cfg.proxy.as_ref())
            .unwrap()
            .expect("credentialed proxy should use a temp config file");
        let cmd = build_base_command(&cfg, None, Some(&proxy_file));
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"--ignore-config".to_owned()));
        assert!(args.contains(&"--config-locations".to_owned()));
        assert!(args.iter().all(|arg| !arg.contains("hunter2")));

        let direct_cmd = build_base_command(&YtDlpConfig::new(), None, None);
        let direct_args: Vec<String> = direct_cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(direct_args.windows(2).any(|pair| pair == ["--proxy", ""]));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn download_media_rejects_reported_path_outside_output_dir() {
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!("mogu-ytdlp-contain-{}", Uuid::new_v4()));
        let out_dir = base.join("out%20dir");
        let outside = base.join("escape.mp4");
        std::fs::create_dir_all(&out_dir).unwrap();
        std::fs::write(&outside, b"outside-data").unwrap();

        let script = base.join("fake-yt-dlp-escape.sh");
        std::fs::write(
            &script,
            format!("#!/bin/sh\necho '{FILEPATH_PREFIX}{}'\n", outside.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cfg = YtDlpConfig::new().with_binary(&script);
        let url = Url::parse("https://www.youtube.com/watch?v=abc123").unwrap();
        let err = download_media(&url, &out_dir, "clip", &cfg, |_| {})
            .await
            .expect_err("path outside output_dir must be rejected");
        assert!(matches!(err, Error::ExternalToolFailed(_)));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn handle_stream_line_sanitizes_secrets_before_truncation_and_matches_quoted_headers() {
        let mut tail = VecDeque::new();
        let mut reported = None;
        let pad = "a".repeat(TAIL_MAX_CHARS + 200);
        let long_url_line = format!(
            "ERROR: https://rr1.googlevideo.com/videoplayback?pad={pad}&sig=super_secret_sig"
        );
        handle_stream_line(&long_url_line, false, &mut tail, &mut reported, &mut |_| {});
        let joined = format_tail(&tail);
        assert!(!joined.contains("super_secret_sig"));

        let quoted_header = "DEBUG: headers={'Cookie': 'SID=quoted_cookie_secret', 'X': '1'}";
        let sanitized = sanitize_tool_error_detail(quoted_header);
        assert!(!sanitized.contains("quoted_cookie_secret"));
    }

    #[test]
    fn proxy_config_file_single_quotes_credentials_for_shlex() {
        let proxy = Url::parse("http://user:pa'ss@127.0.0.1:7890").unwrap();
        let file = create_proxy_config_file(Some(&proxy))
            .unwrap()
            .expect("credentialed proxy file");
        let content = std::fs::read_to_string(file.path()).unwrap();
        assert_eq!(content, "--proxy 'http://user:pa'\\''ss@127.0.0.1:7890/'\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn download_media_accepts_relative_output_dir_and_survives_non_utf8_output() {
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!("mogu-ytdlp-rel-{}", Uuid::new_v4()));
        let rel_dir = base.join("out:dir");
        std::fs::create_dir_all(&rel_dir).unwrap();
        let script = base.join("fake-yt-dlp-ok.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n\
                 target=\"\"\n\
                 prev=\"\"\n\
                 for arg in \"$@\"; do\n\
                   if [ \"$prev\" = \"-P\" ]; then target=\"${{arg#home:}}\"; fi\n\
                   prev=\"$arg\"\n\
                 done\n\
                 printf 'invalid-utf8-\\377\\376\\n'\n\
                 printf 'video-bytes' > \"$target/clip.mp4\"\n\
                 echo '{FILEPATH_PREFIX}'\"$target/clip.mp4\"\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cfg = YtDlpConfig::new().with_binary(&script);
        let url = Url::parse("https://www.youtube.com/watch?v=abc123").unwrap();
        let result = download_media(&url, &rel_dir, "clip", &cfg, |_| {})
            .await
            .expect("download should succeed");
        assert_eq!(result.bytes, b"video-bytes".len() as u64);
        assert!(result.path.ends_with("clip.mp4"));

        let _ = std::fs::remove_dir_all(&base);
    }
}
