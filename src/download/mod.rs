use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use regex::Regex;
use reqwest::{
    Client, Response, StatusCode,
    header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, RANGE},
};
use serde::Serialize;
use tokio::{fs, io::AsyncWriteExt, sync::Semaphore, task::JoinSet};
use url::Url;
use uuid::Uuid;

use crate::{
    error::{Error, Result},
    http,
    model::{MediaKind, Post},
    platforms::Platform,
};

pub const MIN_SPLIT_SIZE: u64 = 10 * 1024 * 1024;
pub const MAX_RETRIES: usize = 3;

/// Receives download progress notifications.
pub trait Progress: Send + Sync {
    fn on_file_start(&self, index: usize, total: usize, label: &str, total_bytes: Option<u64>);
    fn on_bytes(&self, index: usize, downloaded: u64, total_bytes: Option<u64>);
    fn on_file_finish(&self, index: usize);
}

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub output_dir: PathBuf,
    pub proxy: Option<String>,
    pub connections: usize,
    pub concurrency: usize,
    pub save_metadata: bool,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            output_dir: PathBuf::from("downloads"),
            proxy: None,
            connections: 4,
            concurrency: 4,
            save_metadata: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadedFile {
    pub path: PathBuf,
    #[serde(rename = "type")]
    pub kind: MediaKind,
    pub width: u32,
    pub height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadResult {
    pub output_dir: PathBuf,
    pub media: Vec<DownloadedFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskRole {
    Primary,
    LiveVideo,
    DashAudio,
}

#[derive(Debug, Clone)]
struct FileTask {
    index: usize,
    media_index: usize,
    role: TaskRole,
    filename: String,
    final_filename: Option<String>,
    url: String,
    backup_urls: Vec<String>,
}

#[derive(Debug)]
enum AttemptError {
    Retryable(String),
    Fatal(String),
    FallbackToSingle,
}

/// Download all media of a post into a new subdirectory.
pub async fn download_post(
    post: &Post,
    platform: Arc<dyn Platform>,
    options: &DownloadOptions,
    progress: Option<Arc<dyn Progress>>,
) -> Result<DownloadResult> {
    if post.media.is_empty() {
        return Err(Error::MediaUnavailable);
    }

    let allow_platform = Arc::clone(&platform);
    let client = http::download_client(
        options.proxy.clone(),
        &platform.download_identity(),
        move |host| allow_platform.is_media_host(host),
    )?;

    let base_name = post.name();
    let mut output_dir = options.output_dir.join(&base_name);
    let mut counter = 2;
    while output_dir.exists() {
        output_dir = options.output_dir.join(format!("{base_name}_{counter}"));
        counter += 1;
    }
    fs::create_dir_all(&output_dir)
        .await
        .map_err(|source| Error::Storage {
            path: output_dir.clone(),
            source,
        })?;

    if options.save_metadata {
        let metadata_path = output_dir.join("metadata.json");
        let metadata = serde_json::to_string_pretty(post)?;
        if let Err(source) = fs::write(&metadata_path, metadata).await {
            let _ = fs::remove_dir_all(&output_dir).await;
            return Err(Error::Storage {
                path: metadata_path,
                source,
            });
        }
    }

    let tasks = build_tasks(post);
    let total_tasks = tasks.len();
    let connections = options.connections.max(1);
    let concurrency = options.concurrency.max(1);
    let semaphore = Arc::new(Semaphore::new(concurrency));
    let mut set = JoinSet::new();

    for task in tasks.clone() {
        let permit_source = Arc::clone(&semaphore);
        let task_client = client.clone();
        let task_dir = output_dir.clone();
        let task_progress = progress.clone();
        set.spawn(async move {
            let _permit = permit_source
                .acquire_owned()
                .await
                .map_err(|_| Error::Download("下载任务已取消".into()))?;
            download_file(
                &task_client,
                &task_dir,
                &task,
                total_tasks,
                connections,
                task_progress,
            )
            .await
        });
    }

    let mut failure = None;
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                failure = Some(error);
                set.abort_all();
            }
            Err(error) => {
                failure = Some(Error::Download(format!("下载任务异常: {error}")));
                set.abort_all();
            }
        }
        if failure.is_some() {
            while set.join_next().await.is_some() {}
            break;
        }
    }

    if let Some(error) = failure {
        let _ = fs::remove_dir_all(&output_dir).await;
        return Err(error);
    }

    let mut media = Vec::with_capacity(post.media.len());
    for (media_index, item) in post.media.iter().enumerate() {
        let Some(primary) = tasks
            .iter()
            .find(|task| task.media_index == media_index && task.role == TaskRole::Primary)
        else {
            continue;
        };
        let output_path = if let Some(final_filename) = &primary.final_filename {
            let Some(audio) = tasks
                .iter()
                .find(|task| task.media_index == media_index && task.role == TaskRole::DashAudio)
            else {
                let _ = fs::remove_dir_all(&output_dir).await;
                return Err(Error::Download("DASH 音频流任务缺失".into()));
            };
            let video_tmp = output_dir.join(&primary.filename);
            let audio_tmp = output_dir.join(&audio.filename);
            let final_path = output_dir.join(final_filename);
            if let Err(error) = merge_av(&video_tmp, &audio_tmp, &final_path).await {
                let _ = fs::remove_dir_all(&output_dir).await;
                return Err(error);
            }
            let _ = fs::remove_file(&video_tmp).await;
            let _ = fs::remove_file(&audio_tmp).await;
            final_path
        } else {
            output_dir.join(&primary.filename)
        };
        let video_path = tasks
            .iter()
            .find(|task| task.media_index == media_index && task.role == TaskRole::LiveVideo)
            .map(|task| output_dir.join(&task.filename));
        media.push(DownloadedFile {
            path: output_path,
            kind: item.kind,
            width: item.width,
            height: item.height,
            duration: item.duration,
            video_path,
        });
    }

    Ok(DownloadResult { output_dir, media })
}

async fn merge_av(video: &Path, audio: &Path, output: &Path) -> Result<()> {
    let status = tokio::process::Command::new("ffmpeg")
        .arg("-y")
        .arg("-v")
        .arg("error")
        .arg("-i")
        .arg(video)
        .arg("-i")
        .arg(audio)
        .arg("-c")
        .arg("copy")
        .arg("-movflags")
        .arg("+faststart")
        .arg(output)
        .status()
        .await
        .map_err(|error| Error::Download(format!("启动 ffmpeg 失败: {error}")))?;
    if !status.success() {
        return Err(Error::Download(format!(
            "ffmpeg 合并音视频失败 (exit {status})"
        )));
    }
    Ok(())
}

fn build_tasks(post: &Post) -> Vec<FileTask> {
    let name = post.name();
    let multiple = post.media.len() > 1;
    let mut tasks = Vec::new();

    for (media_index, item) in post.media.iter().enumerate() {
        let stem = if multiple {
            format!("{:03}_{}", media_index + 1, name)
        } else {
            name.clone()
        };

        if item.kind == MediaKind::LivePhoto {
            let image_ext = extension_for_url(&item.url, "jpg");
            tasks.push(FileTask {
                index: tasks.len(),
                media_index,
                role: TaskRole::Primary,
                filename: format!("{stem}.{image_ext}"),
                final_filename: None,
                url: item.url.clone(),
                backup_urls: item.backup_urls.clone(),
            });
            if let Some(video_url) = &item.video_url {
                let video_ext = extension_for_url(video_url, "mp4");
                tasks.push(FileTask {
                    index: tasks.len(),
                    media_index,
                    role: TaskRole::LiveVideo,
                    filename: format!("{stem}_video.{video_ext}"),
                    final_filename: None,
                    url: video_url.clone(),
                    backup_urls: Vec::new(),
                });
            }
        } else if item.kind == MediaKind::Video
            && let Some(audio_url) = &item.audio_url
        {
            tasks.push(FileTask {
                index: tasks.len(),
                media_index,
                role: TaskRole::Primary,
                filename: format!(".{stem}.video.m4s"),
                final_filename: Some(format!("{stem}.mp4")),
                url: item.url.clone(),
                backup_urls: item.backup_urls.clone(),
            });
            tasks.push(FileTask {
                index: tasks.len(),
                media_index,
                role: TaskRole::DashAudio,
                filename: format!(".{stem}.audio.m4a"),
                final_filename: None,
                url: audio_url.clone(),
                backup_urls: item.audio_backup_urls.clone(),
            });
        } else {
            let default_ext = match item.kind {
                MediaKind::Image => "jpg",
                MediaKind::Video | MediaKind::Gif => "mp4",
                MediaKind::Audio => "m4a",
                MediaKind::LivePhoto => unreachable!(),
            };
            let ext = extension_for_url(&item.url, default_ext);
            tasks.push(FileTask {
                index: tasks.len(),
                media_index,
                role: TaskRole::Primary,
                filename: format!("{stem}.{ext}"),
                final_filename: None,
                url: item.url.clone(),
                backup_urls: item.backup_urls.clone(),
            });
        }
    }
    tasks
}

async fn download_file(
    client: &Client,
    dir: &Path,
    task: &FileTask,
    total_files: usize,
    connections: usize,
    progress: Option<Arc<dyn Progress>>,
) -> Result<()> {
    let dest = dir.join(&task.filename);
    if let Some(progress) = &progress {
        progress.on_file_start(task.index, total_files, &task.filename, None);
    }

    let mut urls = Vec::with_capacity(1 + task.backup_urls.len());
    urls.push(task.url.clone());
    for backup in &task.backup_urls {
        if !urls.contains(backup) {
            urls.push(backup.clone());
        }
    }

    let mut last_error = None;
    let mut tried = 0usize;
    for url_text in urls {
        tried += 1;
        let Ok(url) = Url::parse(&url_text) else {
            last_error = Some(Error::Download("无效的下载链接".into()));
            continue;
        };
        match download_from_url(
            client,
            &url,
            &dest,
            connections,
            progress.clone(),
            task.index,
        )
        .await
        {
            Ok(()) => {
                if let Some(progress) = &progress {
                    progress.on_file_finish(task.index);
                }
                return Ok(());
            }
            Err(error) => last_error = Some(error),
        }
    }

    if let Some(progress) = &progress {
        progress.on_file_finish(task.index);
    }
    let detail = last_error
        .map(|error| error.to_string())
        .unwrap_or_else(|| "没有可用的下载地址".into());
    Err(Error::Download(format!(
        "{detail}（已尝试 {tried} 个地址）"
    )))
}

async fn download_from_url(
    client: &Client,
    url: &Url,
    dest: &Path,
    connections: usize,
    progress: Option<Arc<dyn Progress>>,
    index: usize,
) -> Result<()> {
    let probe = probe(client, url, connections).await;
    let mut use_multipart = connections > 1
        && probe.supports_range
        && probe.total_size.is_some_and(|size| size >= MIN_SPLIT_SIZE);
    let mut last_error = None;

    for attempt in 0..=MAX_RETRIES {
        if let Some(progress) = &progress {
            progress.on_bytes(index, 0, probe.total_size);
        }
        let outcome = if use_multipart {
            let total = probe.total_size.unwrap_or(0);
            match download_multipart(
                client,
                url,
                dest,
                total,
                connections,
                progress.clone(),
                index,
            )
            .await
            {
                Ok(()) => Ok(()),
                Err(AttemptError::FallbackToSingle) => {
                    use_multipart = false;
                    continue;
                }
                Err(error) => Err(error),
            }
        } else {
            download_single(
                client,
                url,
                dest,
                probe.total_size,
                progress.as_deref(),
                index,
            )
            .await
        };

        match outcome {
            Ok(()) => return Ok(()),
            Err(AttemptError::FallbackToSingle) => {
                use_multipart = false;
                continue;
            }
            Err(AttemptError::Fatal(message)) => return Err(Error::Download(message)),
            Err(AttemptError::Retryable(message)) => {
                last_error = Some(message);
                if attempt < MAX_RETRIES {
                    tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                }
            }
        }
    }

    Err(Error::Download(format!(
        "达到最大重试次数: {}",
        last_error.unwrap_or_default()
    )))
}

#[derive(Debug, Clone, Copy)]
struct RangeProbe {
    supports_range: bool,
    total_size: Option<u64>,
}

async fn probe(client: &Client, url: &Url, connections: usize) -> RangeProbe {
    let mut total_size = None;
    if let Ok(response) = client
        .head(url.as_str())
        .header(ACCEPT_ENCODING, "identity")
        .send()
        .await
        && response.status().is_success()
    {
        total_size = content_length(&response);
    }

    if connections <= 1 {
        return RangeProbe {
            supports_range: false,
            total_size,
        };
    }
    if total_size.is_some_and(|size| size < MIN_SPLIT_SIZE) {
        return RangeProbe {
            supports_range: false,
            total_size,
        };
    }

    match client
        .get(url.as_str())
        .header(ACCEPT_ENCODING, "identity")
        .header(RANGE, "bytes=0-0")
        .send()
        .await
    {
        Ok(response) if response.status() == StatusCode::PARTIAL_CONTENT => {
            if has_non_identity_encoding(&response) {
                return RangeProbe {
                    supports_range: false,
                    total_size,
                };
            }
            if let Some((Some(start), Some(end), Some(total))) =
                parse_content_range(header_str(&response, CONTENT_RANGE).unwrap_or_default())
                && start == 0
                && end == 0
                && total > 0
            {
                return RangeProbe {
                    supports_range: true,
                    total_size: Some(total),
                };
            }
        }
        Ok(response) if response.status() == StatusCode::OK => {
            return RangeProbe {
                supports_range: false,
                total_size: content_length(&response).or(total_size),
            };
        }
        Ok(response) if response.status() == StatusCode::RANGE_NOT_SATISFIABLE => {
            if let Some((_, _, Some(total))) =
                parse_content_range(header_str(&response, CONTENT_RANGE).unwrap_or_default())
            {
                return RangeProbe {
                    supports_range: false,
                    total_size: Some(total),
                };
            }
        }
        _ => {}
    }

    RangeProbe {
        supports_range: false,
        total_size,
    }
}

async fn download_single(
    client: &Client,
    url: &Url,
    dest: &Path,
    total_hint: Option<u64>,
    progress: Option<&dyn Progress>,
    index: usize,
) -> std::result::Result<(), AttemptError> {
    let response = client
        .get(url.as_str())
        .header(ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(network_attempt)?;
    if !response.status().is_success() {
        return Err(classify_status(response.status()));
    }

    let identity_encoding = !has_non_identity_encoding(&response);
    let expected = if identity_encoding {
        content_length(&response)
    } else {
        None
    };
    let total = expected.or(total_hint);
    let temp = temp_file_path(dest);
    let mut file = fs::File::create(&temp)
        .await
        .map_err(|e| AttemptError::Fatal(format!("无法创建临时文件: {e}")))?;

    if let Err(error) = stream_to_file(response, &mut file, total, progress, index).await {
        drop(file);
        let _ = fs::remove_file(&temp).await;
        return Err(error);
    }

    let written = file
        .metadata()
        .await
        .map_err(|e| AttemptError::Fatal(format!("无法读取临时文件信息: {e}")))?
        .len();
    if let Some(expected) = expected
        && written != expected
    {
        drop(file);
        let _ = fs::remove_file(&temp).await;
        return Err(AttemptError::Retryable(format!(
            "下载不完整: 期望 {expected} 字节，实际 {written} 字节"
        )));
    }
    if let Err(error) = file.flush().await {
        drop(file);
        let _ = fs::remove_file(&temp).await;
        return Err(AttemptError::Fatal(format!("写入文件失败: {error}")));
    }
    drop(file);

    if let Err(error) = fs::rename(&temp, dest).await {
        let _ = fs::remove_file(&temp).await;
        return Err(AttemptError::Fatal(format!("保存文件失败: {error}")));
    }
    Ok(())
}

async fn stream_to_file(
    mut response: Response,
    file: &mut fs::File,
    total: Option<u64>,
    progress: Option<&dyn Progress>,
    index: usize,
) -> std::result::Result<(), AttemptError> {
    let mut downloaded = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(network_attempt)? {
        file.write_all(&chunk)
            .await
            .map_err(|e| AttemptError::Fatal(format!("写入文件失败: {e}")))?;
        downloaded += chunk.len() as u64;
        if let Some(progress) = progress {
            progress.on_bytes(index, downloaded, total);
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct Part {
    index: usize,
    start: u64,
    end: u64,
    path: PathBuf,
}

impl Part {
    fn size(&self) -> u64 {
        self.end - self.start + 1
    }
}

async fn download_multipart(
    client: &Client,
    url: &Url,
    dest: &Path,
    total_size: u64,
    connections: usize,
    progress: Option<Arc<dyn Progress>>,
    index: usize,
) -> std::result::Result<(), AttemptError> {
    let temp_dir = temp_dir_path(dest);
    fs::create_dir_all(&temp_dir)
        .await
        .map_err(|e| AttemptError::Fatal(format!("无法创建临时目录: {e}")))?;
    let result = download_multipart_inner(
        client,
        url,
        dest,
        total_size,
        connections,
        progress,
        index,
        &temp_dir,
    )
    .await;
    let _ = fs::remove_dir_all(&temp_dir).await;
    result
}

#[allow(clippy::too_many_arguments)]
async fn download_multipart_inner(
    client: &Client,
    url: &Url,
    dest: &Path,
    total_size: u64,
    connections: usize,
    progress: Option<Arc<dyn Progress>>,
    index: usize,
    temp_dir: &Path,
) -> std::result::Result<(), AttemptError> {
    let parts: Vec<Part> = part_ranges(total_size, connections)
        .into_iter()
        .map(|(part_index, start, end)| Part {
            index: part_index,
            start,
            end,
            path: temp_dir.join(format!("part-{part_index:06}")),
        })
        .collect();

    let state = Arc::new(Mutex::new(vec![0u64; parts.len()]));
    let mut set = JoinSet::new();
    for part in parts.clone() {
        let task_client = client.clone();
        let task_url = url.clone();
        let task_state = Arc::clone(&state);
        let task_progress = progress.clone();
        set.spawn(async move {
            download_part(
                &task_client,
                &task_url,
                &part,
                total_size,
                task_state,
                task_progress,
                index,
            )
            .await
        });
    }

    let mut failure = None;
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                failure = Some(error);
                set.abort_all();
            }
            Err(error) => {
                failure = Some(AttemptError::Retryable(format!("分片任务异常: {error}")));
                set.abort_all();
            }
        }
        if failure.is_some() {
            while set.join_next().await.is_some() {}
            break;
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }

    let complete_path = temp_dir.join("complete.tmp");
    {
        let mut complete = fs::File::create(&complete_path)
            .await
            .map_err(|e| AttemptError::Fatal(format!("无法创建合并文件: {e}")))?;
        for part in &parts {
            let metadata = fs::metadata(&part.path)
                .await
                .map_err(|e| AttemptError::Fatal(format!("分片文件缺失: {e}")))?;
            if metadata.len() != part.size() {
                return Err(AttemptError::Retryable(format!(
                    "分片文件不完整: 期望 {} 字节，实际 {} 字节",
                    part.size(),
                    metadata.len()
                )));
            }
            let mut reader = fs::File::open(&part.path)
                .await
                .map_err(|e| AttemptError::Fatal(format!("无法打开分片文件: {e}")))?;
            tokio::io::copy(&mut reader, &mut complete)
                .await
                .map_err(|e| AttemptError::Fatal(format!("合并分片文件失败: {e}")))?;
        }
        complete
            .flush()
            .await
            .map_err(|e| AttemptError::Fatal(format!("写入合并文件失败: {e}")))?;
        let actual = complete
            .metadata()
            .await
            .map_err(|e| AttemptError::Fatal(format!("无法读取合并文件信息: {e}")))?
            .len();
        if actual != total_size {
            return Err(AttemptError::Retryable(format!(
                "合并后文件大小不匹配: 期望 {total_size} 字节，实际 {actual} 字节"
            )));
        }
    }

    fs::rename(&complete_path, dest)
        .await
        .map_err(|e| AttemptError::Fatal(format!("保存文件失败: {e}")))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn download_part(
    client: &Client,
    url: &Url,
    part: &Part,
    total_size: u64,
    state: Arc<Mutex<Vec<u64>>>,
    progress: Option<Arc<dyn Progress>>,
    index: usize,
) -> std::result::Result<(), AttemptError> {
    for attempt in 0..=MAX_RETRIES {
        update_part_progress(
            &state,
            part.index,
            0,
            progress.as_deref(),
            index,
            total_size,
        );
        let _ = fs::remove_file(&part.path).await;

        let outcome: std::result::Result<(), AttemptError> = async {
            let mut response = client
                .get(url.as_str())
                .header(ACCEPT_ENCODING, "identity")
                .header(RANGE, format!("bytes={}-{}", part.start, part.end))
                .send()
                .await
                .map_err(network_attempt)?;
            let status = response.status();
            if status == StatusCode::OK {
                return Err(AttemptError::FallbackToSingle);
            }
            if status != StatusCode::PARTIAL_CONTENT {
                return Err(classify_status(status));
            }
            if has_non_identity_encoding(&response) {
                return Err(AttemptError::FallbackToSingle);
            }
            let range =
                parse_content_range(header_str(&response, CONTENT_RANGE).unwrap_or_default())
                    .ok_or_else(|| AttemptError::Retryable("分片响应缺少 Content-Range".into()))?;
            match range {
                (Some(start), Some(end), Some(total))
                    if start == part.start && end == part.end && total == total_size => {}
                _ => return Err(AttemptError::Retryable("分片范围不匹配".into())),
            }

            let mut file = fs::File::create(&part.path)
                .await
                .map_err(|e| AttemptError::Fatal(format!("无法创建分片文件: {e}")))?;
            let mut received = 0u64;
            while let Some(chunk) = response.chunk().await.map_err(network_attempt)? {
                file.write_all(&chunk)
                    .await
                    .map_err(|e| AttemptError::Fatal(format!("写入分片失败: {e}")))?;
                received += chunk.len() as u64;
                update_part_progress(
                    &state,
                    part.index,
                    received,
                    progress.as_deref(),
                    index,
                    total_size,
                );
            }
            file.flush()
                .await
                .map_err(|e| AttemptError::Fatal(format!("写入分片失败: {e}")))?;
            if received != part.size() {
                return Err(AttemptError::Retryable(format!(
                    "分片大小不匹配: 期望 {} 字节，实际 {received} 字节",
                    part.size()
                )));
            }
            Ok(())
        }
        .await;

        match outcome {
            Ok(()) => return Ok(()),
            Err(AttemptError::FallbackToSingle) => return Err(AttemptError::FallbackToSingle),
            Err(AttemptError::Fatal(message)) => return Err(AttemptError::Fatal(message)),
            Err(AttemptError::Retryable(message)) => {
                let _ = fs::remove_file(&part.path).await;
                if attempt < MAX_RETRIES {
                    tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                } else {
                    return Err(AttemptError::Retryable(message));
                }
            }
        }
    }
    Err(AttemptError::Retryable("分片下载失败".into()))
}

fn update_part_progress(
    state: &Arc<Mutex<Vec<u64>>>,
    part_index: usize,
    received: u64,
    progress: Option<&dyn Progress>,
    file_index: usize,
    total: u64,
) {
    let downloaded = {
        let Ok(mut guard) = state.lock() else {
            return;
        };
        if let Some(slot) = guard.get_mut(part_index) {
            *slot = received;
        }
        guard.iter().sum::<u64>()
    };
    if let Some(progress) = progress {
        progress.on_bytes(file_index, downloaded, Some(total));
    }
}

fn network_attempt(error: reqwest::Error) -> AttemptError {
    if error.is_timeout() {
        AttemptError::Retryable("网络超时".into())
    } else {
        AttemptError::Retryable(format!("网络错误: {}", error.without_url()))
    }
}

fn classify_status(status: StatusCode) -> AttemptError {
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        AttemptError::Retryable(format!("HTTP {}", status.as_u16()))
    } else {
        AttemptError::Fatal(format!("HTTP {}", status.as_u16()))
    }
}

fn header_str(response: &Response, name: reqwest::header::HeaderName) -> Option<&str> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
}

fn content_length(response: &Response) -> Option<u64> {
    header_str(response, CONTENT_LENGTH).and_then(|value| value.trim().parse().ok())
}

fn has_non_identity_encoding(response: &Response) -> bool {
    header_str(response, CONTENT_ENCODING).is_some_and(|value| {
        let value = value.trim().to_ascii_lowercase();
        !value.is_empty() && value != "identity"
    })
}

fn temp_file_path(dest: &Path) -> PathBuf {
    let file_name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("download");
    dest.with_file_name(format!(".{file_name}.{}.part", Uuid::new_v4().simple()))
}

fn temp_dir_path(dest: &Path) -> PathBuf {
    let file_name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("download");
    dest.with_file_name(format!(".{file_name}.{}.tmp", Uuid::new_v4().simple()))
}

fn extension_for_url(raw: &str, default: &str) -> String {
    let Ok(url) = Url::parse(raw) else {
        return default.to_owned();
    };
    let ext = Path::new(url.path())
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase());
    if let Some(ext) = ext
        && matches!(
            ext.as_str(),
            "jpg"
                | "jpeg"
                | "png"
                | "webp"
                | "gif"
                | "mp4"
                | "mov"
                | "webm"
                | "m4v"
                | "m4a"
                | "mp3"
                | "aac"
                | "ogg"
                | "wav"
                | "flac"
        )
    {
        return ext;
    }
    default.to_owned()
}

fn parse_content_range(header: &str) -> Option<(Option<u64>, Option<u64>, Option<u64>)> {
    static RANGE_RE: OnceLock<Regex> = OnceLock::new();
    let re = RANGE_RE.get_or_init(|| {
        Regex::new(r"(?i)^bytes\s+(?:(\d+)-(\d+)|(\*))/(\d+|\*)$")
            .expect("constant Content-Range regex must compile")
    });
    let caps = re.captures(header.trim())?;
    let start = caps.get(1).and_then(|m| m.as_str().parse().ok());
    let end = caps.get(2).and_then(|m| m.as_str().parse().ok());
    let total = match caps.get(4)?.as_str() {
        "*" => None,
        value => Some(value.parse().ok()?),
    };
    Some((start, end, total))
}

fn part_ranges(total_size: u64, connections: usize) -> Vec<(usize, u64, u64)> {
    let max_parts = total_size.div_ceil(MIN_SPLIT_SIZE).max(1) as usize;
    let part_count = connections.max(1).min(max_parts);
    let part_size = total_size.div_ceil(part_count as u64);
    let mut parts = Vec::with_capacity(part_count);
    for index in 0..part_count {
        let start = index as u64 * part_size;
        if start >= total_size {
            break;
        }
        let end = (start + part_size - 1).min(total_size - 1);
        parts.push((index, start, end));
    }
    parts
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::{SocketAddr, TcpListener},
        sync::atomic::{AtomicBool, Ordering},
    };

    use super::*;
    use crate::model::{PlatformId, PostKind};

    struct TestServer {
        addr: SocketAddr,
        stop: Arc<AtomicBool>,
    }

    impl TestServer {
        fn start(data: Vec<u8>, honor_range: bool) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
            let addr = listener.local_addr().expect("test server address");
            listener
                .set_nonblocking(true)
                .expect("nonblocking listener");
            let stop = Arc::new(AtomicBool::new(false));
            let data = Arc::new(data);
            let stop_thread = Arc::clone(&stop);

            std::thread::spawn(move || {
                while !stop_thread.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let data = Arc::clone(&data);
                            std::thread::spawn(move || {
                                let _ = stream.set_nonblocking(false);
                                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                                let mut buffer = [0u8; 4096];
                                let count = stream.read(&mut buffer).unwrap_or(0);
                                let request = String::from_utf8_lossy(&buffer[..count]);
                                let mut lines = request.lines();
                                let method = lines
                                    .next()
                                    .unwrap_or_default()
                                    .split_whitespace()
                                    .next()
                                    .unwrap_or_default()
                                    .to_owned();
                                let mut range = None;
                                for line in lines {
                                    let Some((name, value)) = line.split_once(':') else {
                                        continue;
                                    };
                                    if !name.eq_ignore_ascii_case("range") {
                                        continue;
                                    }
                                    let Some(spec) = value.trim().strip_prefix("bytes=") else {
                                        continue;
                                    };
                                    let Some((start, end)) = spec.split_once('-') else {
                                        continue;
                                    };
                                    if let (Ok(start), Ok(end)) =
                                        (start.parse::<usize>(), end.parse::<usize>())
                                    {
                                        range = Some((start, end));
                                    }
                                }

                                let total = data.len();
                                if method == "HEAD" {
                                    let header = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n"
                                    );
                                    let _ = stream.write_all(header.as_bytes());
                                } else if honor_range && let Some((start, end)) = range {
                                    let end = end.min(total.saturating_sub(1));
                                    let body = &data[start..=end];
                                    let header = format!(
                                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{total}\r\nConnection: close\r\n\r\n",
                                        body.len()
                                    );
                                    let _ = stream.write_all(header.as_bytes());
                                    let _ = stream.write_all(body);
                                } else {
                                    let header = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                                    );
                                    let _ = stream.write_all(header.as_bytes());
                                    let _ = stream.write_all(&data);
                                }
                            });
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });

            Self { addr, stop }
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    fn test_client() -> Client {
        Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("test client")
    }

    #[tokio::test]
    async fn downloads_small_file_single_stream() {
        let data: Vec<u8> = (0..4096).map(|index| (index % 251) as u8).collect();
        let server = TestServer::start(data.clone(), true);
        let url = Url::parse(&format!("http://{}/small.bin", server.addr)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("small.bin");

        download_from_url(&test_client(), &url, &dest, 4, None, 0)
            .await
            .unwrap();

        assert_eq!(std::fs::read(&dest).unwrap(), data);
    }

    #[tokio::test]
    async fn downloads_large_file_with_multipart() {
        let total = (MIN_SPLIT_SIZE + 1024 * 1024) as usize;
        let data: Vec<u8> = (0..total).map(|index| (index % 251) as u8).collect();
        let server = TestServer::start(data.clone(), true);
        let url = Url::parse(&format!("http://{}/large.bin", server.addr)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("large.bin");

        download_from_url(&test_client(), &url, &dest, 4, None, 0)
            .await
            .unwrap();

        assert_eq!(std::fs::read(&dest).unwrap(), data);
    }

    #[test]
    fn parses_content_range_forms() {
        assert_eq!(
            parse_content_range("bytes 0-0/12345"),
            Some((Some(0), Some(0), Some(12345)))
        );
        assert_eq!(
            parse_content_range("bytes 100-199/*"),
            Some((Some(100), Some(199), None))
        );
        assert_eq!(
            parse_content_range("bytes */500"),
            Some((None, None, Some(500)))
        );
        assert_eq!(parse_content_range("garbage"), None);
    }

    #[test]
    fn splits_large_files() {
        let total = 100 * 1024 * 1024;
        let parts = part_ranges(total, 4);
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], (0, 0, 25 * 1024 * 1024 - 1));
        assert_eq!(parts[3].2, total - 1);

        let parts = part_ranges(15 * 1024 * 1024, 4);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].2 + 1, 15 * 1024 * 1024 / 2);

        let parts = part_ranges(10 * 1024 * 1024, 4);
        assert_eq!(parts.len(), 1);
    }

    #[test]
    fn derives_extensions_from_urls() {
        assert_eq!(
            extension_for_url("https://wx1.sinaimg.cn/large/a.PNG", "jpg"),
            "png"
        );
        assert_eq!(
            extension_for_url("https://f.video.weibocdn.com/video.mp4", "jpg"),
            "mp4"
        );
        assert_eq!(
            extension_for_url("https://g.us.sinaimg.cn/gif.mp4", "gif"),
            "mp4"
        );
        assert_eq!(
            extension_for_url("https://f.video.weibocdn.com/noext", "mp4"),
            "mp4"
        );
    }

    #[test]
    fn builds_numbered_tasks_for_multiple_media() {
        let post = Post {
            platform: PlatformId::Weibo,
            id: "RxXcJu4Fb".into(),
            kind: PostKind::Image,
            title: "标题".into(),
            content: String::new(),
            raw_url: String::new(),
            author: None,
            media: vec![
                crate::model::MediaItem::image(
                    "https://wx1.sinaimg.cn/large/a.jpg".into(),
                    None,
                    10,
                    20,
                ),
                crate::model::MediaItem::image(
                    "https://wx1.sinaimg.cn/large/b.jpg".into(),
                    None,
                    10,
                    20,
                ),
            ],
        };
        let tasks = build_tasks(&post);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].filename, "001_标题.jpg");
        assert_eq!(tasks[1].filename, "002_标题.jpg");
    }

    #[test]
    fn builds_dash_video_and_audio_tasks() {
        let mut media = crate::model::MediaItem::video(
            "https://upos-sz-estgoss.bilivideo.com/video.m4s".into(),
            None,
            3840,
            2160,
            Some(10.0),
            vec![],
        );
        media.audio_url = Some("https://upos-sz-estgoss.bilivideo.com/audio.m4a".into());
        media.audio_backup_urls = vec!["https://upos-sz-mirrorcos.bilivideo.com/audio.m4a".into()];
        let post = Post {
            platform: PlatformId::Bilibili,
            id: "BV1R6NFzXE1H".into(),
            kind: PostKind::Video,
            title: "DASH 测试".into(),
            content: String::new(),
            raw_url: String::new(),
            author: None,
            media: vec![media],
        };
        let tasks = build_tasks(&post);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].role, TaskRole::Primary);
        assert_eq!(tasks[0].filename, ".DASH-测试.video.m4s");
        assert_eq!(tasks[0].final_filename.as_deref(), Some("DASH-测试.mp4"));
        assert_eq!(tasks[1].role, TaskRole::DashAudio);
        assert_eq!(tasks[1].filename, ".DASH-测试.audio.m4a");
        assert_eq!(
            tasks[1].url,
            "https://upos-sz-estgoss.bilivideo.com/audio.m4a"
        );
        assert_eq!(
            tasks[1].backup_urls,
            vec!["https://upos-sz-mirrorcos.bilivideo.com/audio.m4a".to_owned()]
        );
    }

    #[tokio::test]
    async fn merges_audio_and_video_streams_with_ffmpeg() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("video.m4s");
        let audio = dir.path().join("audio.m4a");
        let output = dir.path().join("output.mp4");

        let status = tokio::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x64:rate=10",
                "-t",
                "1",
                "-c:v",
                "mpeg4",
                "-an",
                "-f",
                "mp4",
            ])
            .arg(&video)
            .status()
            .await
            .expect("ffmpeg should be installed");
        assert!(status.success());

        let status = tokio::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440",
                "-t",
                "1",
                "-c:a",
                "aac",
            ])
            .arg(&audio)
            .status()
            .await
            .expect("ffmpeg should be installed");
        assert!(status.success());

        merge_av(&video, &audio, &output).await.unwrap();
        assert!(output.exists());
        assert!(std::fs::metadata(&output).unwrap().len() > 1000);
    }
}
