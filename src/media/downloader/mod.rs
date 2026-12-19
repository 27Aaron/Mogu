//! Secure HTTPS downloads with host, redirect, size, and disk safeguards.

mod http;
mod progress;
mod segment;
mod size_probe;
mod ssrf;
mod write;

#[cfg(test)]
mod tests;

pub use size_probe::{enrich_missing_size_hints, enrich_missing_size_hints_with_proxy};

use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};

use reqwest::{
    Client, Response,
    header::{ACCEPT, ACCEPT_ENCODING, HeaderValue, ORIGIN, REFERER, USER_AGENT},
};
use tokio::time::timeout;
use tracing::Instrument;
use url::Url;

use crate::{
    error::{Error, Result},
    model::MediaSource,
};

use self::http::{
    check_response_status, checked_content_length, extract_if_range_validator,
    map_reqwest_download_error, parse_content_range, pinned_http_client, proxy_http_client,
    reject_encoded_response, retry_transient_downloads, strong_etag,
};
use self::progress::ProgressReporter;
use self::ssrf::{normalize_allowed_hosts, resolve_public_addresses, validate_media_url};
use self::write::{
    PathClaim, WrittenMedia, acquire_path_claim, create_private_file, discard_stale_partials,
    effective_resume_offset, enforce_disk_write_budget, ensure_free_disk_space,
    existing_media_file, extension_from_content_type, extension_from_url, is_trusted_own_file,
    media_task_path, open_private_file_append, partial_task_path, path_with_better_extension,
    safe_file_stem, write_chunks,
};

const MAX_REDIRECTS: usize = 5;
pub(super) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Default wall-clock limit for one media download, including retries.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
const REQUEST_TIMEOUT: Duration = DEFAULT_REQUEST_TIMEOUT;
const DOWNLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const DEFAULT_MEDIA_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
pub(super) const DOWNLOAD_RETRY_DELAYS: [Duration; 2] =
    [Duration::from_secs(1), Duration::from_secs(2)];

/// Request headers used to identify media downloads.
#[derive(Clone, Debug, Default)]
pub struct DownloadRequestIdentity {
    pub origin: Option<String>,
    pub referer: Option<String>,
    pub user_agent: Option<String>,
}

/// Cumulative whole-percent download progress.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
}

pub(super) type ProgressCallback = Arc<dyn Fn(DownloadProgress) + Send + Sync + 'static>;

/// Post-download decryption hook supplied by the platform layer.
///
/// The generic downloader never knows the encryption scheme; it only invokes
/// this when a [`MediaSource`] carries a `decode_key`.
pub type DecryptFn =
    for<'a> fn(&'a Path, u64) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>>;

struct ClaimedMediaPath {
    path: PathBuf,
    path_claim: Option<Arc<PathClaim>>,
}

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Performs the validated request for one media URL at a resume offset.
///
/// Production uses [`MediaDownloader::follow_redirects`]; tests substitute a
/// scripted origin so the transfer state machine runs offline.
type Fetch<'a> = Arc<dyn Fn(u64) -> BoxFuture<'a, Result<Response>> + Send + Sync + 'a>;

struct DownloadTarget<'a> {
    /// In-progress file bound to the source URL.
    partial_path: &'a Path,
    /// Name the transfer takes only once it is complete and validated.
    final_path: &'a Path,
    path_claim: Option<Arc<PathClaim>>,
}

/// Temporary download that deletes itself on drop unless retained.
#[derive(Debug)]
#[must_use = "downloaded media must be uploaded, kept, or explicitly cleaned up"]
pub struct DownloadedMedia {
    pub path: PathBuf,
    pub bytes: u64,
    /// Whether an existing file was reused and retained on drop.
    pub skipped: bool,
    armed: bool,
    path_claim: Option<Arc<PathClaim>>,
}

impl DownloadedMedia {
    pub(super) fn new(path: PathBuf, bytes: u64) -> Self {
        Self {
            path,
            bytes,
            skipped: false,
            armed: true,
            path_claim: None,
        }
    }

    /// Wraps an existing file without taking cleanup ownership.
    pub(super) fn reused(path: PathBuf, bytes: u64) -> Self {
        Self {
            path,
            bytes,
            skipped: true,
            armed: false,
            path_claim: None,
        }
    }

    fn with_path_claim(mut self, path_claim: Option<Arc<PathClaim>>) -> Self {
        self.path_claim = path_claim;
        self
    }

    pub async fn cleanup(&self) -> Result<()> {
        if self.skipped {
            return Ok(());
        }
        match tokio::fs::remove_file(&self.path).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Error::Io(error)),
        }
    }

    /// Retains the file and returns its path.
    pub fn into_path(mut self) -> PathBuf {
        self.armed = false;
        std::mem::take(&mut self.path)
    }

    /// Alias for [`Self::into_path`].
    pub fn keep(self) -> PathBuf {
        self.into_path()
    }

    async fn relocate(mut self, target: PathBuf) -> Result<Self> {
        if self.path == target {
            return Ok(self);
        }
        if let Err(rename_error) = tokio::fs::rename(&self.path, &target).await {
            #[cfg(not(windows))]
            return Err(Error::Storage {
                path: target,
                source: rename_error,
            });

            #[cfg(windows)]
            {
                // Windows rename cannot replace a file; remove only a verified target.
                match tokio::fs::symlink_metadata(&target).await {
                    Ok(metadata) if metadata.is_file() => {}
                    Ok(_) => {
                        return Err(Error::Storage {
                            path: target,
                            source: std::io::Error::other(crate::i18n::t(
                                "media.dl.target_not_regular",
                            )),
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        return Err(Error::Storage {
                            path: target,
                            source: rename_error,
                        });
                    }
                    Err(source) => {
                        return Err(Error::Storage {
                            path: target,
                            source,
                        });
                    }
                }
                tokio::fs::remove_file(&target)
                    .await
                    .map_err(|source| Error::Storage {
                        path: target.clone(),
                        source,
                    })?;
                tokio::fs::rename(&self.path, &target)
                    .await
                    .map_err(|source| Error::Storage {
                        path: target.clone(),
                        source,
                    })?;
            }
        }
        self.path = target;
        Ok(self)
    }
}

impl Drop for DownloadedMedia {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Downloads media over HTTPS under explicit network and storage limits.
#[derive(Clone)]
pub struct MediaDownloader {
    workspace_dir: Arc<PathBuf>,
    allowed_hosts: Arc<std::collections::HashSet<String>>,
    request_timeout: Duration,
    request_identity: DownloadRequestIdentity,
    disk_write_budget: Arc<StdMutex<DiskWriteBudget>>,
    file_stem: Option<Arc<str>>,
    skip_existing: bool,
    decrypt: Option<DecryptFn>,
    proxy: Option<Url>,
    concurrency: usize,
    connections: usize,
}

impl std::fmt::Debug for MediaDownloader {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MediaDownloader")
            .field("workspace_dir", &self.workspace_dir)
            .field("allowed_hosts_count", &self.allowed_hosts.len())
            .field("request_timeout", &self.request_timeout)
            .field("file_stem", &self.file_stem)
            .field("skip_existing", &self.skip_existing)
            .field("has_decryptor", &self.decrypt.is_some())
            .field("has_proxy", &self.proxy.is_some())
            .field("concurrency", &self.concurrency)
            .field("connections", &self.connections)
            .finish()
    }
}

#[derive(Debug, Default)]
pub(super) struct DiskWriteBudget {
    pub(super) unchecked_bytes: u64,
}

impl MediaDownloader {
    /// Creates a downloader with an explicit host allowlist.
    pub fn with_allowed_hosts(
        workspace_dir: impl Into<PathBuf>,
        allowed_hosts: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<Self> {
        Self::with_options(
            workspace_dir,
            allowed_hosts,
            REQUEST_TIMEOUT,
            DownloadRequestIdentity::default(),
        )
    }

    pub fn with_options(
        workspace_dir: impl Into<PathBuf>,
        allowed_hosts: impl IntoIterator<Item = impl AsRef<str>>,
        request_timeout: Duration,
        request_identity: DownloadRequestIdentity,
    ) -> Result<Self> {
        if request_timeout.is_zero() {
            return Err(Error::Config(
                crate::i18n::t("media.dl.timeout_positive").to_owned(),
            ));
        }
        let allowed_hosts = normalize_allowed_hosts(allowed_hosts)?;
        validate_request_identity(&request_identity)?;

        Ok(Self {
            workspace_dir: Arc::new(workspace_dir.into()),
            allowed_hosts: Arc::new(allowed_hosts),
            request_timeout,
            request_identity,
            disk_write_budget: Arc::new(StdMutex::new(DiskWriteBudget::default())),
            file_stem: None,
            skip_existing: true,
            decrypt: None,
            proxy: None,
            concurrency: 1,
            connections: 1,
        })
    }

    pub fn allowed_hosts(&self) -> &std::collections::HashSet<String> {
        self.allowed_hosts.as_ref()
    }

    pub fn with_file_stem(mut self, file_stem: impl Into<String>) -> Self {
        let stem = file_stem.into();
        self.file_stem = safe_file_stem(&stem).map(Arc::from);
        self
    }

    pub fn with_proxy(mut self, proxy: Option<Url>) -> Self {
        self.proxy = proxy;
        self
    }

    /// Clamped to `1..=16`.
    pub fn with_concurrency(mut self, concurrency: usize) -> Self {
        self.concurrency = concurrency.clamp(1, segment::MAX_CONCURRENCY);
        self
    }

    pub fn concurrency(&self) -> usize {
        self.concurrency
    }

    /// Clamped to `1..=16`; disabled for encrypted streams or servers refusing `Range`.
    pub fn with_connections(mut self, connections: usize) -> Self {
        self.connections = connections.clamp(1, segment::MAX_CONNECTIONS);
        self
    }

    pub fn connections(&self) -> usize {
        self.connections
    }

    /// Installs the platform-provided post-download decryption hook.
    pub fn with_decryptor(mut self, decrypt: Option<DecryptFn>) -> Self {
        self.decrypt = decrypt;
        self
    }

    pub fn file_stem(&self) -> Option<&str> {
        self.file_stem.as_deref()
    }

    /// Controls complete-file reuse; enabled by default.
    pub fn with_skip_existing(mut self, skip_existing: bool) -> Self {
        self.skip_existing = skip_existing;
        self
    }

    pub fn skip_existing(&self) -> bool {
        self.skip_existing
    }

    /// Clones the downloader with a timeout no greater than the current limit.
    pub fn with_timeout(&self, request_timeout: Duration) -> Result<Self> {
        if request_timeout.is_zero() {
            return Err(Error::Config(
                crate::i18n::t("media.dl.timeout_positive").to_owned(),
            ));
        }
        Ok(Self {
            workspace_dir: Arc::clone(&self.workspace_dir),
            allowed_hosts: Arc::clone(&self.allowed_hosts),
            request_timeout: self.request_timeout.min(request_timeout),
            request_identity: self.request_identity.clone(),
            disk_write_budget: Arc::clone(&self.disk_write_budget),
            file_stem: self.file_stem.clone(),
            skip_existing: self.skip_existing,
            decrypt: self.decrypt,
            proxy: self.proxy.clone(),
            concurrency: self.concurrency,
            connections: self.connections,
        })
    }

    pub async fn download(&self, source: &MediaSource) -> Result<DownloadedMedia> {
        self.download_indexed(source, 0).await
    }

    /// Downloads one source; a non-zero `sequence` adds a multi-file suffix.
    ///
    /// Keyed sources are decrypted and validated before the file is published.
    pub async fn download_indexed(
        &self,
        source: &MediaSource,
        sequence: u32,
    ) -> Result<DownloadedMedia> {
        self.download_source_with_callback(source, None, sequence)
            .await
    }

    pub async fn download_url(&self, url: &Url) -> Result<DownloadedMedia> {
        self.download_url_with_callback(url, None, None, None, 0)
            .await
    }

    /// Downloads each source separately (respecting [`Self::concurrency`]) and
    /// cancels/rolls back new files on failure.
    pub async fn download_all<'a, I>(&self, sources: I) -> Result<Vec<DownloadedMedia>>
    where
        I: IntoIterator<Item = &'a MediaSource>,
    {
        let span = tracing::info_span!("media.download_all", concurrency = self.concurrency);
        async move {
            let items: Vec<(u32, MediaSource)> = sources
                .into_iter()
                .enumerate()
                .map(|(index, source)| {
                    let sequence = u32::try_from(index).map_err(|_| {
                        Error::Config(crate::i18n::t("media.dl.source_count_overflow").into())
                    })?;
                    Ok((sequence, source.clone()))
                })
                .collect::<Result<Vec<_>>>()?;
            if items.is_empty() {
                return Err(Error::MediaUnavailable);
            }

            if self.concurrency <= 1 || items.len() <= 1 {
                let mut saved = Vec::with_capacity(items.len());
                for (sequence, source) in &items {
                    match self
                        .download_source_with_callback(source, None, *sequence)
                        .await
                    {
                        Ok(media) => saved.push(media),
                        Err(error) => {
                            for media in saved.drain(..) {
                                let _ = media.cleanup().await;
                            }
                            return Err(error);
                        }
                    }
                }
                return Ok(saved);
            }

            let semaphore = Arc::new(tokio::sync::Semaphore::new(self.concurrency));
            let mut join_set = tokio::task::JoinSet::new();
            let total = items.len();
            for (index, (sequence, source)) in items.into_iter().enumerate() {
                let downloader = self.clone();
                let permit_pool = Arc::clone(&semaphore);
                join_set.spawn(async move {
                    let _permit = permit_pool.acquire_owned().await.map_err(|_| {
                        Error::Download(crate::i18n::t("media.dl.concurrency_closed").into())
                    })?;
                    let media = downloader
                        .download_source_with_callback(&source, None, sequence)
                        .await?;
                    Ok::<(usize, DownloadedMedia), Error>((index, media))
                });
            }

            let mut ordered: Vec<Option<DownloadedMedia>> = (0..total).map(|_| None).collect();
            let mut first_error: Option<Error> = None;

            while let Some(joined) = join_set.join_next().await {
                match joined {
                    Ok(Ok((idx, media))) => {
                        if first_error.is_some() {
                            let _ = media.cleanup().await;
                        } else {
                            ordered[idx] = Some(media);
                        }
                    }
                    Ok(Err(error)) => {
                        if first_error.is_none() {
                            first_error = Some(error);
                            join_set.abort_all();
                        }
                    }
                    Err(join_err) => {
                        if first_error.is_none() {
                            first_error = Some(Error::Download(crate::i18n::tf(
                                "media.dl.concurrency_task_aborted",
                                &[("error", &join_err.to_string())],
                            )));
                            join_set.abort_all();
                        }
                    }
                }
            }

            if let Some(error) = first_error {
                for slot in ordered.into_iter().flatten() {
                    let _ = slot.cleanup().await;
                }
                return Err(error);
            }

            Ok(ordered.into_iter().flatten().collect())
        }
        .instrument(span)
        .await
    }

    /// Tries sources in order, decrypting and validating keyed BMFF media.
    pub async fn download_playable<'a, I>(&self, sources: I) -> Result<DownloadedMedia>
    where
        I: IntoIterator<Item = &'a MediaSource>,
    {
        self.download_playable_with_progress(sources, |_| {}).await
    }

    /// Adds whole-percent progress to [`Self::download_playable`].
    ///
    /// The synchronous callback should return promptly.
    pub async fn download_playable_with_progress<'a, I, F>(
        &self,
        sources: I,
        on_progress: F,
    ) -> Result<DownloadedMedia>
    where
        I: IntoIterator<Item = &'a MediaSource>,
        F: Fn(DownloadProgress) + Send + Sync + 'static,
    {
        self.download_playable_indexed_with_progress(sources, 0, on_progress)
            .await
    }

    /// Adds a sequence suffix to [`Self::download_playable_with_progress`],
    /// for one video among several independent media items.
    pub async fn download_playable_indexed_with_progress<'a, I, F>(
        &self,
        sources: I,
        sequence: u32,
        on_progress: F,
    ) -> Result<DownloadedMedia>
    where
        I: IntoIterator<Item = &'a MediaSource>,
        F: Fn(DownloadProgress) + Send + Sync + 'static,
    {
        let callback: ProgressCallback = Arc::new(on_progress);
        let span = tracing::info_span!("media.download_playable");
        async move {
            let mut last_error = None;
            for source in sources {
                let host = source.url.host_str().unwrap_or("-");
                let attempt = tracing::info_span!(
                    "media.download_source",
                    host,
                    has_decode_key = source.decode_key.is_some()
                );
                match self
                    .download_source_with_callback(source, Some(Arc::clone(&callback)), sequence)
                    .instrument(attempt)
                    .await
                {
                    Ok(media) => return Ok(media),
                    Err(error) => last_error = Some(error),
                }
            }
            Err(last_error.unwrap_or(Error::MediaUnavailable))
        }
        .instrument(span)
        .await
    }

    /// Downloads one source with whole-percent progress when length is known.
    ///
    /// The synchronous callback should return promptly.
    pub async fn download_with_progress<F>(
        &self,
        source: &MediaSource,
        on_progress: F,
    ) -> Result<DownloadedMedia>
    where
        F: Fn(DownloadProgress) + Send + Sync + 'static,
    {
        self.download_indexed_with_progress(source, 0, on_progress)
            .await
    }

    /// Adds a sequence suffix to [`Self::download_with_progress`].
    pub async fn download_indexed_with_progress<F>(
        &self,
        source: &MediaSource,
        sequence: u32,
        on_progress: F,
    ) -> Result<DownloadedMedia>
    where
        F: Fn(DownloadProgress) + Send + Sync + 'static,
    {
        self.download_source_with_callback(source, Some(Arc::new(on_progress)), sequence)
            .await
    }

    async fn download_source_with_callback(
        &self,
        source: &MediaSource,
        progress_callback: Option<ProgressCallback>,
        sequence: u32,
    ) -> Result<DownloadedMedia> {
        self.download_url_with_callback(
            &source.url,
            source.size_hint,
            progress_callback,
            source.decode_key,
            sequence,
        )
        .await
    }

    async fn download_url_with_callback(
        &self,
        url: &Url,
        size_hint: Option<u64>,
        progress_callback: Option<ProgressCallback>,
        decode_key: Option<u64>,
        sequence: u32,
    ) -> Result<DownloadedMedia> {
        self.download_slot(
            url,
            size_hint,
            progress_callback,
            decode_key,
            sequence,
            follow_redirects_fetcher(self, url),
        )
        .await
    }

    /// Downloads `url` into its slot without ever damaging a finished file.
    ///
    /// A slot is the final name derived from the stem and sequence. The final
    /// name only ever holds complete files: transfers run in a URL-bound
    /// partial, and the partial takes the final name through one rename once it
    /// is complete, decrypted, and validated. An existing file is reused when a
    /// trusted size confirms it, otherwise the origin is asked, and it is
    /// replaced only by a transfer that finished.
    async fn download_slot<'a>(
        &self,
        url: &Url,
        size_hint: Option<u64>,
        progress_callback: Option<ProgressCallback>,
        decode_key: Option<u64>,
        sequence: u32,
        fetch: Fetch<'a>,
    ) -> Result<DownloadedMedia> {
        let path_claim = timeout(
            self.request_timeout,
            acquire_path_claim(
                self.workspace_dir.as_path(),
                self.file_stem.as_deref(),
                sequence,
            ),
        )
        .await
        .map_err(|_| Error::Download(crate::i18n::t("media.dl.lock_wait_timeout").to_owned()))??
        .map(Arc::new);

        let final_path = media_task_path(
            self.workspace_dir.as_path(),
            url,
            self.file_stem.as_deref(),
            sequence,
        );
        let existing = if self.skip_existing {
            existing_media_file(
                self.workspace_dir.as_path(),
                self.file_stem.as_deref(),
                sequence,
                extension_from_url(url),
            )
            .await
        } else {
            None
        };
        if let Some((path, bytes)) = existing
            .as_ref()
            .filter(|(_, bytes)| Some(*bytes) == size_hint)
        {
            if self.file_stem.is_some() {
                discard_stale_partials(&final_path, None).await;
            }
            tracing::info!(
                path = %path.display(),
                bytes,
                "reusing complete local media file"
            );
            return Ok(DownloadedMedia::reused(path.clone(), *bytes).with_path_claim(path_claim));
        }

        let partial_path = partial_task_path(&final_path, url);
        if self.file_stem.is_some() {
            discard_stale_partials(&final_path, Some(&partial_path)).await;
        }
        let final_path = Arc::new(final_path);
        let partial_path = Arc::new(partial_path);
        // Stable paths enable resume; encrypted prefixes always restart.
        let allow_resume = decode_key.is_none();

        let result = match timeout(
            self.request_timeout,
            retry_transient_downloads(
                || {
                    let partial_path = Arc::clone(&partial_path);
                    let final_path = Arc::clone(&final_path);
                    let existing = existing.clone();
                    let fetch = Arc::clone(&fetch);
                    let progress_callback = progress_callback.clone();
                    let path_claim = path_claim.clone();
                    async move {
                        let resume_from = if allow_resume {
                            // Resume only a partial this user wrote for this URL.
                            tokio::fs::symlink_metadata(partial_path.as_path())
                                .await
                                .ok()
                                .filter(|meta| {
                                    meta.is_file()
                                        && !meta.file_type().is_symlink()
                                        && is_trusted_own_file(meta)
                                })
                                .map_or(0, |meta| meta.len())
                        } else {
                            let _ = tokio::fs::remove_file(partial_path.as_path()).await;
                            0
                        };
                        self.download_url_within_deadline(
                            decode_key,
                            existing.as_ref(),
                            DownloadTarget {
                                partial_path: partial_path.as_path(),
                                final_path: final_path.as_path(),
                                path_claim,
                            },
                            progress_callback,
                            resume_from,
                            &fetch,
                        )
                        .await
                    }
                },
                &DOWNLOAD_RETRY_DELAYS,
            ),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(Error::Download(
                crate::i18n::t("media.dl.total_timeout").to_owned(),
            )),
        };

        if result.is_err() {
            let _ = tokio::fs::remove_file(partial_path.as_path()).await;
        }
        result
    }

    async fn download_url_within_deadline<'a>(
        &self,
        decode_key: Option<u64>,
        existing: Option<&(PathBuf, u64)>,
        target: DownloadTarget<'_>,
        progress_callback: Option<ProgressCallback>,
        mut resume_from: u64,
        fetch: &Fetch<'a>,
    ) -> Result<DownloadedMedia> {
        let DownloadTarget {
            partial_path,
            final_path,
            path_claim,
        } = target;
        let mut existing = existing;
        // Permit one clean restart when resume is unsupported.
        for _ in 0..2 {
            if resume_from == 0
                && let Some((existing_path, existing_bytes)) = existing
            {
                // A finished file is in the slot but no trusted size confirms
                // it belongs to this URL. Ask the origin instead of overwriting
                // it on faith: a 416 whose total equals the local length proves
                // the copy is complete.
                let probe = fetch(*existing_bytes).await?;
                existing = None;
                let complete = probe.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE
                    && parse_content_range(probe.headers()).is_some_and(|range| {
                        range.start.is_none() && range.total == Some(*existing_bytes)
                    });
                if complete {
                    tracing::info!(
                        path = %existing_path.display(),
                        bytes = existing_bytes,
                        "reusing complete local media file"
                    );
                    return Ok(
                        DownloadedMedia::reused(existing_path.clone(), *existing_bytes)
                            .with_path_claim(path_claim),
                    );
                }
                if !probe.status().is_success()
                    && probe.status() != reqwest::StatusCode::RANGE_NOT_SATISFIABLE
                {
                    // The real request would only repeat this failure.
                    check_response_status(probe.status())?;
                }
            }
            let response = fetch(resume_from).await?;
            let status = response.status();
            if resume_from > 0 && status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                // A 416 makes the local partial untrustworthy.
                let _ = tokio::fs::remove_file(&partial_path).await;
                resume_from = 0;
                continue;
            }
            let Some(next_resume) = effective_resume_offset(resume_from, status) else {
                return check_response_status(status)
                    .map(|()| unreachable!("successful status should yield a resume offset"));
            };
            if resume_from > 0 && next_resume == 0 {
                // The server ignored `Range`; retry without the partial file.
                let _ = tokio::fs::remove_file(&partial_path).await;
                resume_from = 0;
                continue;
            }
            resume_from = next_resume;
            if !(resume_from > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT) {
                check_response_status(status)?;
            }
            reject_encoded_response(&response)?;

            // Rename extension-less files only after a complete transfer.
            let mut completed_path = final_path.to_path_buf();
            if let Some(ext) = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .and_then(extension_from_content_type)
            {
                completed_path = path_with_better_extension(completed_path, ext);
            }
            // Keyed sources are BMFF video.
            if decode_key.is_some() {
                completed_path = path_with_better_extension(completed_path, "mp4");
            }

            let content_length = checked_content_length(&response)?;
            let (total_hint, ranged_response_length) = if resume_from > 0 {
                let range = parse_content_range(response.headers());
                let valid_range = range.is_some_and(|range| {
                    range.start == Some(resume_from)
                        && range.total.is_some()
                        && content_length
                            .is_none_or(|length| range.response_length() == Some(length))
                });
                if !valid_range {
                    // Never append a non-conforming range response.
                    let _ = tokio::fs::remove_file(&partial_path).await;
                    resume_from = 0;
                    continue;
                }
                let range = range.expect("validated range is present");
                (range.total, range.response_length())
            } else {
                (content_length, None)
            };
            if total_hint == Some(0) {
                return Err(Error::InvalidMedia(
                    crate::i18n::t("media.dl.empty_response").to_owned(),
                ));
            }

            let accepts_bytes = response
                .headers()
                .get(reqwest::header::ACCEPT_RANGES)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.eq_ignore_ascii_case("bytes"));
            let if_range_validator = extract_if_range_validator(response.headers());
            let expected_etag = strong_etag(response.headers()).map(str::to_owned);
            let resolved_url = response.url().clone();
            if self.connections > 1
                && resume_from == 0
                && decode_key.is_none()
                && accepts_bytes
                && let Some(total) = total_hint
                && let Some(ranges) =
                    segment::plan_byte_ranges(total, self.connections, decode_key.is_some())
            {
                drop(response);
                if let Some(media) = self
                    .download_segmented(
                        resolved_url,
                        total,
                        ranges,
                        if_range_validator.as_deref(),
                        expected_etag.as_deref(),
                        progress_callback.clone(),
                        ClaimedMediaPath {
                            path: partial_path.to_path_buf(),
                            path_claim: path_claim.clone(),
                        },
                    )
                    .await?
                {
                    return media.relocate(completed_path).await;
                }
                let fallback_response = fetch(0).await?;
                check_response_status(fallback_response.status())?;
                reject_encoded_response(&fallback_response)?;
                let fallback_length = checked_content_length(&fallback_response)?;
                if fallback_length == Some(0) {
                    return Err(Error::InvalidMedia(
                        crate::i18n::t("media.dl.empty_response").to_owned(),
                    ));
                }
                let media = self
                    .stream_response(
                        fallback_response,
                        (fallback_length, None),
                        progress_callback,
                        true,
                        ClaimedMediaPath {
                            path: partial_path.to_path_buf(),
                            path_claim: path_claim.clone(),
                        },
                        0,
                    )
                    .await?;
                return media.relocate(completed_path).await;
            }

            let media = self
                .stream_response(
                    response,
                    (total_hint, ranged_response_length),
                    progress_callback,
                    decode_key.is_none(),
                    ClaimedMediaPath {
                        path: partial_path.to_path_buf(),
                        path_claim: path_claim.clone(),
                    },
                    resume_from,
                )
                .await?;
            // Nothing takes the final name until it is complete and decrypted.
            let media = decrypt_downloaded_media(media, decode_key, self.decrypt).await?;
            return media.relocate(completed_path).await;
        }
        Err(Error::Download(
            crate::i18n::t("media.dl.retry_failed").into(),
        ))
    }

    /// Returns `Ok(None)` when the origin refuses `206 Partial Content` or
    /// its entity validator changes between segments.
    #[allow(clippy::too_many_arguments)]
    async fn download_segmented(
        &self,
        url: Url,
        total_bytes: u64,
        ranges: Vec<std::ops::RangeInclusive<u64>>,
        if_range_validator: Option<&str>,
        expected_etag: Option<&str>,
        progress_callback: Option<ProgressCallback>,
        target: ClaimedMediaPath,
    ) -> Result<Option<DownloadedMedia>> {
        use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
        use tokio::io::AsyncWriteExt;

        let parent = target.path.parent().unwrap_or(self.workspace_dir.as_path());
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|source| Error::Storage {
                path: parent.to_path_buf(),
                source,
            })?;
        // Segments live alongside the merged partial until copy completes (2x peak).
        ensure_free_disk_space(parent, total_bytes.saturating_mul(2))?;

        let seg_count = ranges.len();
        let seg_paths: Vec<PathBuf> = (0..seg_count)
            .map(|idx| {
                let mut name = target.path.as_os_str().to_os_string();
                name.push(format!(".seg{idx}"));
                PathBuf::from(name)
            })
            .collect();

        for seg_path in &seg_paths {
            let _ = tokio::fs::remove_file(seg_path).await;
        }

        struct SegCleanup(Vec<PathBuf>);
        impl Drop for SegCleanup {
            fn drop(&mut self) {
                for p in &self.0 {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        let _cleanup = SegCleanup(seg_paths.clone());

        let downloaded_total = Arc::new(AtomicU64::new(0));
        // Stores `percent + 1` (0 means nothing reported yet) so `fetch_max`
        // guarantees monotonically non-decreasing progress across concurrent segments.
        let max_reported_pct_plus_one = Arc::new(AtomicU8::new(0));
        let validator: Option<Arc<str>> = if_range_validator.map(Arc::from);
        let etag_expected: Option<Arc<str>> = expected_etag.map(Arc::from);
        let parent_dir = Arc::new(parent.to_path_buf());
        let mut join_set = tokio::task::JoinSet::new();

        for (idx, range) in ranges.into_iter().enumerate() {
            let downloader = self.clone();
            let seg_url = url.clone();
            let seg_path = seg_paths[idx].clone();
            let counter = Arc::clone(&downloaded_total);
            let max_pct = Arc::clone(&max_reported_pct_plus_one);
            let cb = progress_callback.clone();
            let validator = validator.clone();
            let etag_expected = etag_expected.clone();
            let parent_dir = Arc::clone(&parent_dir);
            join_set.spawn(async move {
                let start = *range.start();
                let end = *range.end();
                let expected = end - start + 1;
                let mut response = downloader
                    .follow_redirects_range(seg_url, start, end, validator.as_deref())
                    .await?;
                if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                    return Ok::<bool, Error>(false);
                }
                reject_encoded_response(&response)?;
                if let Some(expected_tag) = etag_expected.as_deref()
                    && strong_etag(response.headers()).is_some_and(|actual| actual != expected_tag)
                {
                    return Ok(false);
                }
                let cr = parse_content_range(response.headers());
                let valid = cr.is_some_and(|r| {
                    r.start == Some(start) && r.end == Some(end) && r.total == Some(total_bytes)
                });
                if !valid {
                    return Ok(false);
                }

                let mut file = create_private_file(seg_path.clone())
                    .await?
                    .into_tokio_file()?;
                let mut written = 0_u64;
                let mut checked_disk_space = false;
                while let Some(chunk) = timeout(DOWNLOAD_IDLE_TIMEOUT, response.chunk())
                    .await
                    .map_err(|_| {
                        Error::Network(crate::i18n::t("media.dl.segment_timeout").to_owned())
                    })?
                    .map_err(map_reqwest_download_error)?
                {
                    if chunk.is_empty() {
                        continue;
                    }
                    let chunk_len = chunk.len() as u64;
                    written = written.saturating_add(chunk_len);
                    if written > expected {
                        return Err(Error::Download(
                            crate::i18n::t("media.dl.segment_overflow").to_owned(),
                        ));
                    }
                    enforce_disk_write_budget(
                        parent_dir.as_path(),
                        &downloader.disk_write_budget,
                        chunk_len,
                        &mut checked_disk_space,
                    )?;
                    file.write_all(&chunk)
                        .await
                        .map_err(|source| Error::Storage {
                            path: seg_path.clone(),
                            source,
                        })?;
                    let done = counter.fetch_add(chunk_len, Ordering::Relaxed) + chunk_len;
                    if let Some(cb) = &cb {
                        let pct = ((done.saturating_mul(100)) / total_bytes).min(100) as u8;
                        let encoded = pct + 1;
                        if max_pct.fetch_max(encoded, Ordering::Relaxed) < encoded {
                            cb(DownloadProgress {
                                downloaded_bytes: done.min(total_bytes),
                                total_bytes,
                                percent: pct,
                            });
                        }
                    }
                }
                file.flush().await.map_err(|source| Error::Storage {
                    path: seg_path.clone(),
                    source,
                })?;
                if written != expected {
                    return Err(Error::Download(
                        crate::i18n::t("media.dl.segment_incomplete").to_owned(),
                    ));
                }
                Ok(true)
            });
        }

        let mut all_ranged = true;
        let mut first_error: Option<Error> = None;
        while let Some(res) = join_set.join_next().await {
            match res {
                Ok(Ok(true)) => {}
                Ok(Ok(false)) => {
                    all_ranged = false;
                    join_set.abort_all();
                    break;
                }
                Ok(Err(err)) => {
                    first_error = Some(err);
                    join_set.abort_all();
                    break;
                }
                Err(join_err) => {
                    first_error = Some(Error::Download(crate::i18n::tf(
                        "media.dl.segment_task_aborted",
                        &[("error", &join_err.to_string())],
                    )));
                    join_set.abort_all();
                    break;
                }
            }
        }
        // Drain aborted segment tasks so file handles close before `_cleanup` unlinks them.
        while join_set.join_next().await.is_some() {}

        if let Some(err) = first_error {
            return Err(err);
        }
        if !all_ranged {
            return Ok(None);
        }

        ensure_free_disk_space(parent, total_bytes)?;
        let _ = tokio::fs::remove_file(&target.path).await;
        let mut merged = create_private_file(target.path.clone())
            .await?
            .into_tokio_file()?;
        // Remove the partially merged file if copying fails or is cancelled.
        struct MergeGuard {
            path: PathBuf,
            armed: bool,
        }
        impl Drop for MergeGuard {
            fn drop(&mut self) {
                if self.armed {
                    let _ = std::fs::remove_file(&self.path);
                }
            }
        }
        let mut merge_guard = MergeGuard {
            path: target.path.clone(),
            armed: true,
        };

        let mut total_written = 0_u64;
        for seg_path in &seg_paths {
            let mut reader =
                tokio::fs::File::open(seg_path)
                    .await
                    .map_err(|source| Error::Storage {
                        path: seg_path.clone(),
                        source,
                    })?;
            let copied = tokio::io::copy(&mut reader, &mut merged)
                .await
                .map_err(|source| Error::Storage {
                    path: target.path.clone(),
                    source,
                })?;
            total_written = total_written.saturating_add(copied);
        }
        merged.flush().await.map_err(|source| Error::Storage {
            path: target.path.clone(),
            source,
        })?;
        drop(merged);
        if total_written != total_bytes {
            return Err(Error::Download(
                crate::i18n::t("media.dl.segment_merged_mismatch").to_owned(),
            ));
        }

        merge_guard.armed = false;
        let media = DownloadedMedia::new(target.path, total_written);
        Ok(Some(media.with_path_claim(target.path_claim)))
    }

    async fn follow_redirects_range(
        &self,
        initial_url: Url,
        start: u64,
        end: u64,
        if_range: Option<&str>,
    ) -> Result<Response> {
        let mut current = initial_url;
        let mut pinned_clients = HashMap::<String, Client>::new();
        let proxied_client = match self.proxy.as_ref() {
            Some(proxy) => Some(proxy_http_client(proxy, self.request_timeout)?),
            None => None,
        };
        let range_header = format!("bytes={start}-{end}");

        for redirect_count in 0..=MAX_REDIRECTS {
            let host = validate_media_url(&current, &self.allowed_hosts)?.to_ascii_lowercase();
            let client = if let Some(client) = proxied_client.as_ref() {
                client
            } else {
                let port = current.port_or_known_default().unwrap_or(443);
                let client_key = format!("{host}:{port}");
                if !pinned_clients.contains_key(&client_key) {
                    let addresses = resolve_public_addresses(&host, port).await?;
                    let client = pinned_http_client(&host, &addresses, self.request_timeout)?;
                    pinned_clients.insert(client_key.clone(), client);
                }
                pinned_clients.get(&client_key).ok_or_else(|| {
                    Error::Download(crate::i18n::t("media.dl.http_client_init_failed").to_owned())
                })?
            };

            let mut request = client
                .get(current.clone())
                .header(ACCEPT, "*/*")
                .header(ACCEPT_ENCODING, "identity")
                .header(reqwest::header::RANGE, &range_header);
            if let Some(validator) = if_range {
                request = request.header(reqwest::header::IF_RANGE, validator);
            }
            if let Some(origin) = self.request_identity.origin.as_deref() {
                request = request.header(ORIGIN, origin);
            }
            if let Some(referer) = self.request_identity.referer.as_deref() {
                request = request.header(REFERER, referer);
            }
            let user_agent = self
                .request_identity
                .user_agent
                .as_deref()
                .unwrap_or(DEFAULT_MEDIA_USER_AGENT);
            request = request.header(USER_AGENT, user_agent);
            let response = request.send().await.map_err(map_reqwest_download_error)?;

            if !response.status().is_redirection() {
                return Ok(response);
            }
            if redirect_count == MAX_REDIRECTS {
                return Err(Error::Download(
                    crate::i18n::t("media.dl.redirect_too_many").to_owned(),
                ));
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .ok_or_else(|| {
                    Error::Download(crate::i18n::t("media.dl.redirect_missing_location").to_owned())
                })?
                .to_str()
                .map_err(|_| {
                    Error::Download(crate::i18n::t("media.dl.redirect_invalid_location").to_owned())
                })?;
            current = current.join(location).map_err(|_| {
                Error::Download(crate::i18n::t("media.dl.redirect_invalid_location").to_owned())
            })?;
        }
        Err(Error::Download(
            crate::i18n::t("media.dl.redirect_too_many").to_owned(),
        ))
    }

    async fn follow_redirects(&self, initial_url: Url, resume_from: u64) -> Result<Response> {
        let mut current = initial_url;
        let mut pinned_clients = HashMap::<String, Client>::new();
        let proxied_client = match self.proxy.as_ref() {
            Some(proxy) => Some(proxy_http_client(proxy, self.request_timeout)?),
            None => None,
        };

        for redirect_count in 0..=MAX_REDIRECTS {
            let host = validate_media_url(&current, &self.allowed_hosts)?.to_ascii_lowercase();
            let client = if let Some(client) = proxied_client.as_ref() {
                client
            } else {
                let port = current.port_or_known_default().unwrap_or(443);
                // Pin each host and port independently.
                let client_key = format!("{host}:{port}");
                if !pinned_clients.contains_key(&client_key) {
                    let addresses = resolve_public_addresses(&host, port).await?;
                    let client = pinned_http_client(&host, &addresses, self.request_timeout)?;
                    pinned_clients.insert(client_key.clone(), client);
                }
                pinned_clients.get(&client_key).ok_or_else(|| {
                    Error::Download(crate::i18n::t("media.dl.http_client_init_failed").to_owned())
                })?
            };

            let response = self
                .request_with_client(client, &current, resume_from)
                .await?;

            if !response.status().is_redirection() {
                return Ok(response);
            }

            if redirect_count == MAX_REDIRECTS {
                return Err(Error::Download(
                    crate::i18n::t("media.dl.redirect_too_many").to_owned(),
                ));
            }

            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .ok_or_else(|| {
                    Error::Download(crate::i18n::t("media.dl.redirect_missing_location").to_owned())
                })?
                .to_str()
                .map_err(|_| {
                    Error::Download(crate::i18n::t("media.dl.redirect_invalid_location").to_owned())
                })?;

            current = current.join(location).map_err(|_| {
                Error::Download(crate::i18n::t("media.dl.redirect_invalid_location").to_owned())
            })?;
        }

        Err(Error::Download(
            crate::i18n::t("media.dl.redirect_too_many").to_owned(),
        ))
    }

    async fn request_with_client(
        &self,
        client: &Client,
        url: &Url,
        resume_from: u64,
    ) -> Result<Response> {
        let mut request = client
            .get(url.clone())
            .header(ACCEPT, "*/*")
            .header(ACCEPT_ENCODING, "identity");
        if resume_from > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={resume_from}-"));
        }
        if let Some(origin) = self.request_identity.origin.as_deref() {
            request = request.header(ORIGIN, origin);
        }
        if let Some(referer) = self.request_identity.referer.as_deref() {
            request = request.header(REFERER, referer);
        }
        let user_agent = self
            .request_identity
            .user_agent
            .as_deref()
            .unwrap_or(DEFAULT_MEDIA_USER_AGENT);
        request = request.header(USER_AGENT, user_agent);
        request.send().await.map_err(map_reqwest_download_error)
    }

    async fn stream_response(
        &self,
        mut response: Response,
        length_hints: (Option<u64>, Option<u64>),
        progress_callback: Option<ProgressCallback>,
        retain_partial: bool,
        target: ClaimedMediaPath,
        resume_from: u64,
    ) -> Result<DownloadedMedia> {
        let ClaimedMediaPath { path, path_claim } = target;
        let (content_length, ranged_response_length) = length_hints;
        // Delay filesystem changes until the response is validated.
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|source| Error::Storage {
                    path: parent.to_path_buf(),
                    source,
                })?;
            // Fail before moving gigabytes when the remainder cannot fit.
            if let Some(total) = content_length {
                ensure_free_disk_space(parent, total.saturating_sub(resume_from))?;
            }
        }
        let pending_file = if resume_from > 0 {
            open_private_file_append(path.clone(), resume_from).await?
        } else {
            let _ = tokio::fs::remove_file(&path).await;
            create_private_file(path.clone()).await?
        }
        .with_path_claim(path_claim);
        let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
        let disk_write_budget = Arc::clone(&self.disk_write_budget);
        let (progress_reporter, _progress_guard) =
            ProgressReporter::new(content_length, progress_callback, resume_from);
        let initial_bytes = resume_from;

        let writer = tokio::task::spawn_blocking(move || -> Result<WrittenMedia> {
            write_chunks(
                pending_file,
                &mut receiver,
                progress_reporter,
                disk_write_budget,
                initial_bytes,
            )
        });

        let mut streamed_bytes = resume_from;
        let stream_result: Result<()> = async {
            loop {
                let chunk = timeout(DOWNLOAD_IDLE_TIMEOUT, response.chunk())
                    .await
                    .map_err(|_| {
                        Error::Network(crate::i18n::t("media.dl.read_timeout").to_owned())
                    })?
                    .map_err(map_reqwest_download_error)?;
                let Some(chunk) = chunk else {
                    break;
                };
                streamed_bytes =
                    streamed_bytes
                        .checked_add(chunk.len() as u64)
                        .ok_or_else(|| {
                            Error::Download(crate::i18n::t("media.dl.size_overflow").into())
                        })?;

                sender.send(chunk).await.map_err(|_| {
                    Error::Download(crate::i18n::t("media.dl.write_failed").to_owned())
                })?;
            }
            Ok(())
        }
        .await;

        drop(sender);
        let writer_result = match writer.await {
            Ok(result) => result,
            Err(_) => {
                let _ = tokio::fs::remove_file(&path).await;
                return Err(Error::Download(
                    crate::i18n::t("media.dl.write_task_failed").to_owned(),
                ));
            }
        };

        // Prefer the writer's concrete storage error.
        let outcome = writer_result?;
        if let Err(error) = stream_result {
            if retain_partial && outcome.media.bytes > 0 && matches!(error, Error::Network(_)) {
                // Retain an unencrypted prefix for the next retry.
                let _ = outcome.media.into_path();
            }
            return Err(error);
        }

        if outcome.media.bytes != streamed_bytes {
            return Err(Error::Download(
                crate::i18n::t("media.dl.write_incomplete").to_owned(),
            ));
        }
        if let Some(expected) = ranged_response_length {
            let transferred = streamed_bytes.saturating_sub(resume_from);
            if transferred != expected {
                if retain_partial && transferred < expected {
                    let _ = outcome.media.into_path();
                }
                return Err(Error::Network(
                    crate::i18n::t("media.dl.content_range_mismatch").to_owned(),
                ));
            }
        }
        if resume_from > 0 {
            tracing::debug!(
                event = "media_download_resumed",
                resume_from,
                total = streamed_bytes,
                "resumed partial media download"
            );
        }

        let disk_bytes = match tokio::fs::metadata(&outcome.media.path).await {
            Ok(metadata) => metadata.len(),
            Err(source) => {
                return Err(Error::Storage {
                    path: self.workspace_dir.as_ref().clone(),
                    source,
                });
            }
        };
        if disk_bytes != outcome.media.bytes {
            return Err(Error::Download(
                crate::i18n::t("media.dl.write_size_mismatch").to_owned(),
            ));
        }

        if disk_bytes == 0 {
            return Err(Error::InvalidMedia(
                crate::i18n::t("media.dl.empty_response").to_owned(),
            ));
        }

        if let Some(expected) = content_length
            && disk_bytes != expected
        {
            if retain_partial && disk_bytes < expected {
                let _ = outcome.media.into_path();
            }
            return Err(Error::Network(
                crate::i18n::t("media.dl.content_length_mismatch").to_owned(),
            ));
        }

        let WrittenMedia {
            media,
            mut progress_reporter,
        } = outcome;
        if let Some(reporter) = &mut progress_reporter {
            reporter.report_complete(media.bytes);
        }

        Ok(media)
    }
}

/// Applies the platform decryptor to a keyed download and validates the result.
async fn decrypt_downloaded_media(
    media: DownloadedMedia,
    decode_key: Option<u64>,
    decrypt: Option<DecryptFn>,
) -> Result<DownloadedMedia> {
    let Some(key) = decode_key else {
        return Ok(media);
    };
    let Some(decrypt) = decrypt else {
        let _ = media.cleanup().await;
        return Err(Error::Config(
            crate::i18n::t("media.dl.decryptor_missing").to_owned(),
        ));
    };
    match decrypt(&media.path, key).await {
        Ok(_) => match crate::media::file_prefix_looks_like_bmff(&media.path).await {
            Ok(true) => Ok(media),
            Ok(false) => {
                let _ = media.cleanup().await;
                Err(Error::InvalidMedia(
                    crate::i18n::t("media.dl.decode_key_mismatch").into(),
                ))
            }
            Err(error) => {
                let _ = media.cleanup().await;
                Err(error)
            }
        },
        Err(error) => {
            let _ = media.cleanup().await;
            Err(error)
        }
    }
}

/// Production [`Fetch`]: every request goes through the SSRF boundary.
fn follow_redirects_fetcher<'a>(downloader: &'a MediaDownloader, url: &'a Url) -> Fetch<'a> {
    Arc::new(move |resume_from: u64| {
        Box::pin(downloader.follow_redirects(url.clone(), resume_from))
            as BoxFuture<'a, Result<Response>>
    })
}

fn validate_request_identity(identity: &DownloadRequestIdentity) -> Result<()> {
    for value in [
        identity.origin.as_deref(),
        identity.referer.as_deref(),
        identity.user_agent.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        HeaderValue::try_from(value)
            .map_err(|_| Error::Config(crate::i18n::t("media.dl.invalid_header_id").to_owned()))?;
    }
    Ok(())
}
