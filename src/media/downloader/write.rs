//! Private file creation, resumable writes, and disk-space guards.

use std::{
    collections::hash_map::DefaultHasher,
    fs::{File, OpenOptions},
    hash::{Hash, Hasher},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use tokio::sync::mpsc;
use uuid::Uuid;

use crate::{Error, Result};

use super::progress::ProgressReporter;
use super::{DiskWriteBudget, DownloadedMedia};

#[cfg(unix)]
pub(super) const MIN_FREE_DISK_BYTES: u64 = 512 * 1024 * 1024;
const DISK_CHECK_INTERVAL_BYTES: u64 = 16 * 1024 * 1024;
const FILE_WRITE_BUFFER_BYTES: usize = 64 * 1024;
const PARTIAL_SUFFIX: &str = ".part";

/// Final name of a media slot: `{stem}`, `{stem}_{sequence}`, or a fresh UUID.
///
/// The stem is sanitized and extensions come from a fixed table, so the name
/// can never leave the workspace directory.
fn slot_path(directory: &Path, file_stem: Option<&str>, sequence: u32) -> PathBuf {
    let name = match file_stem.and_then(safe_file_stem) {
        Some(stem) => {
            if sequence == 0 {
                stem
            } else {
                format!("{stem}_{sequence}")
            }
        }
        _ => Uuid::new_v4().hyphenated().to_string(),
    };
    directory.join(name)
}

pub(super) fn media_task_path(
    directory: &Path,
    url: &url::Url,
    file_stem: Option<&str>,
    sequence: u32,
) -> PathBuf {
    slot_path(directory, file_stem, sequence).with_extension(extension_from_url(url))
}

/// In-progress file for `final_path`, bound to one exact source URL.
///
/// The final name only ever holds complete files, so a transfer in progress
/// lives beside it under a `.part` name. The name embeds a fingerprint of the
/// source URL: a partial is resumed only by the URL that created it, and a
/// different variant (or a rotated signature) in the same slot restarts from
/// zero instead of appending its bytes to a foreign file. The fingerprint is a
/// non-cryptographic std hash; it guards against accidental mismatches only.
pub(super) fn partial_task_path(final_path: &Path, url: &url::Url) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    url.as_str().hash(&mut hasher);
    let mut name = final_path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{:016x}{PARTIAL_SUFFIX}", hasher.finish()));
    final_path.with_file_name(name)
}

/// Deletes in-progress files left in this slot by other source URLs.
///
/// `keep` preserves the partial that may be resumed. Stale files appear
/// whenever a slot is requested with a new signed URL, so each download under
/// the slot's claim collapses them back to at most one.
pub(super) async fn discard_stale_partials(slot: &Path, keep: Option<&Path>) {
    let Some(prefix) = slot
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| format!("{name}."))
    else {
        return;
    };
    let Ok(mut entries) = tokio::fs::read_dir(slot.parent().unwrap_or(slot)).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let is_stale_partial = entry.file_type().await.is_ok_and(|kind| kind.is_file())
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(PARTIAL_SUFFIX))
            && Some(entry.path().as_path()) != keep;
        if is_stale_partial {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

pub(super) fn safe_file_stem(raw: &str) -> Option<String> {
    let stem = crate::model::sanitize_filename_component(raw);
    (!stem.is_empty()).then_some(stem)
}

#[derive(Debug)]
pub(super) struct PathClaim {
    _file: File,
    #[cfg(unix)]
    path: PathBuf,
}

#[cfg(unix)]
impl Drop for PathClaim {
    fn drop(&mut self) {
        // Remove the lock while it is still the inode we opened. A waiter that
        // already opened this inode revalidates after locking it and retries on
        // the path, so unlinking here cannot split writers across two locks.
        // On non-Unix (Windows), unlinking an open file puts it in
        // DELETE_PENDING and breaks concurrent CreateFileW waiters with
        // PermissionDenied, so the lock file is left in place there.
        if claim_file_is_current(&self._file, &self.path) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(super) async fn acquire_path_claim(
    directory: &Path,
    file_stem: Option<&str>,
    sequence: u32,
) -> Result<Option<PathClaim>> {
    let Some(stem) = file_stem.and_then(safe_file_stem) else {
        return Ok(None);
    };
    let base = if sequence == 0 {
        stem
    } else {
        format!("{stem}_{sequence}")
    };
    tokio::fs::create_dir_all(directory)
        .await
        .map_err(|source| Error::Storage {
            path: directory.to_path_buf(),
            source,
        })?;
    let lock_path = directory.join(format!(".{base}.mogu.lock"));

    loop {
        let file = open_lock_file(lock_path.clone()).await?;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(std::fs::TryLockError::Error(source)) => {
                    return Err(Error::Storage {
                        path: lock_path.clone(),
                        source,
                    });
                }
            }
        }
        if claim_file_is_current(&file, &lock_path) {
            return Ok(Some(PathClaim {
                _file: file,
                #[cfg(unix)]
                path: lock_path,
            }));
        }
        // The lock file was removed or replaced while we waited; reopen the
        // current inode and try again.
    }
}

async fn open_lock_file(lock_path: PathBuf) -> Result<File> {
    let storage_path = lock_path.clone();
    tokio::task::spawn_blocking(move || {
        if let Ok(metadata) = std::fs::symlink_metadata(&lock_path)
            && (!metadata.is_file() || metadata.file_type().is_symlink())
        {
            return Err(std::io::Error::other(crate::i18n::t(
                "media.dl.lock_not_regular",
            )));
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(&lock_path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(std::io::Error::other(crate::i18n::t(
                "media.dl.lock_not_regular",
            )));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 {
                return Err(std::io::Error::other(crate::i18n::t(
                    "media.dl.lock_multi_hardlink",
                )));
            }
            if !is_trusted_own_file(&metadata) {
                return Err(std::io::Error::other(crate::i18n::t(
                    "media.dl.lock_untrusted",
                )));
            }
        }
        Ok(file)
    })
    .await
    .map_err(|error| Error::Storage {
        path: storage_path.clone(),
        source: std::io::Error::other(crate::i18n::tf(
            "media.dl.lock_task_failed",
            &[("error", &error.to_string())],
        )),
    })?
    .map_err(|source| Error::Storage {
        path: storage_path,
        source,
    })
}

/// Whether `path` still refers to the inode `file` opened and locked.
pub(super) fn claim_file_is_current(file: &File, path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (Ok(opened), Ok(current)) = (file.metadata(), std::fs::symlink_metadata(path)) else {
            return false;
        };
        current.is_file() && opened.dev() == current.dev() && opened.ino() == current.ino()
    }
    #[cfg(not(unix))]
    {
        let _ = (file, path);
        true
    }
}

const EXISTING_MEDIA_EXTS: &[&str] = &[
    "mp4", "m4v", "mov", "m4s", "webm", "mkv", "flv", "mpeg", "mpg", "ts", "jpg", "jpeg", "png",
    "webp", "gif", "avif", "heic", "mp3", "m4a", "aac", "ogg", "bin",
];

/// Finds a regular `{stem}` or `{stem}_{n}` media file in `directory`.
///
/// The file is only reported, not judged complete: the caller confirms its
/// length against a trusted size hint or the origin before reusing it.
pub(super) async fn existing_media_file(
    directory: &Path,
    file_stem: Option<&str>,
    sequence: u32,
    preferred_ext: &str,
) -> Option<(PathBuf, u64)> {
    // Unnamed slots get a fresh UUID per download, so nothing can be reused.
    file_stem.and_then(safe_file_stem)?;
    let slot = slot_path(directory, file_stem, sequence);

    let mut exts = Vec::with_capacity(EXISTING_MEDIA_EXTS.len() + 1);
    exts.push(preferred_ext);
    for ext in EXISTING_MEDIA_EXTS {
        if *ext != preferred_ext {
            exts.push(*ext);
        }
    }

    for ext in exts {
        let path = slot.with_extension(ext);
        // Reuse only regular files owned by the workspace path.
        let Ok(meta) = tokio::fs::symlink_metadata(&path).await else {
            continue;
        };
        if !meta.is_file() || meta.file_type().is_symlink() || !is_trusted_own_file(&meta) {
            continue;
        }
        let len = meta.len();
        if len > 0 && has_recognizable_media_header(&path).await {
            return Some((path, len));
        }
    }
    None
}

/// Whether a workspace file belongs to this user alone.
///
/// In a group- or world-writable directory another user could pre-create a
/// slot's name. Only a file this user owns that nobody else may write is
/// trusted for reuse or resume; anything else is replaced, never appended to.
/// Read permission does not matter: a download the user made readable with
/// `chmod` is still the user's own file.
#[cfg(unix)]
pub(super) fn is_trusted_own_file(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    // SAFETY: `geteuid` takes no arguments and dereferences nothing.
    let effective_user = unsafe { libc::geteuid() };
    metadata.uid() == effective_user && metadata.permissions().mode() & 0o022 == 0
}

#[cfg(not(unix))]
pub(super) fn is_trusted_own_file(_metadata: &std::fs::Metadata) -> bool {
    true
}

async fn has_recognizable_media_header(path: &Path) -> bool {
    let fast_match = match tokio::fs::File::open(path).await {
        Ok(mut file) => {
            use tokio::io::AsyncReadExt;
            let mut header = [0_u8; 512];
            match file.read(&mut header).await {
                Ok(n) => looks_like_media_header(&header[..n]),
                Err(_) => return false,
            }
        }
        Err(_) => return false,
    };
    if fast_match {
        return true;
    }
    crate::media::file_prefix_looks_like_bmff(path)
        .await
        .unwrap_or(false)
}

pub(super) fn looks_like_media_header(header: &[u8]) -> bool {
    header.starts_with(&[0xff, 0xd8, 0xff]) // JPEG
        || header.starts_with(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']) // PNG
        || header.starts_with(b"GIF87a")
        || header.starts_with(b"GIF89a")
        || (header.len() >= 12 && header.starts_with(b"RIFF") && &header[8..12] == b"WEBP")
        || header.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) // Matroska / WebM
        || header.starts_with(b"FLV")
        || header.starts_with(b"OggS")
        || header.starts_with(&[0, 0, 1, 0xba]) // MPEG program stream
        || header.starts_with(&[0, 0, 1, 0xb3]) // MPEG video sequence
        || header.starts_with(b"ID3")
        || looks_like_mpeg_audio_frame(header)
        || looks_like_aac_adts_frame(header)
        || (header.len() > 376
            && header[0] == 0x47
            && header[188] == 0x47
            && header[376] == 0x47) // MPEG transport stream
}

fn looks_like_aac_adts_frame(header: &[u8]) -> bool {
    header.len() >= 7 && header[0] == 0xff && header[1] & 0xf6 == 0xf0 && header[2] & 0x3c != 0x3c
}

fn looks_like_mpeg_audio_frame(header: &[u8]) -> bool {
    if header.len() < 4 || header[0] != 0xff || header[1] & 0xe0 != 0xe0 {
        return false;
    }
    let version = header[1] & 0x18;
    let layer = header[1] & 0x06;
    let bitrate = header[2] & 0xf0;
    let sample_rate = header[2] & 0x0c;
    version != 0x08 && layer != 0 && !matches!(bitrate, 0 | 0xf0) && sample_rate != 0x0c
}

/// Infers a safe URL extension, falling back to `bin`.
pub(super) fn extension_from_url(url: &url::Url) -> &'static str {
    let path = url.path().to_ascii_lowercase();
    if let Some(ext) = extension_from_path_segment(&path) {
        return ext;
    }

    let query = url.query().unwrap_or("").to_ascii_lowercase();
    // Extension-less keyed media is inferred from signed video query keys.
    if path.contains("stodownload") {
        if query.contains("picformat") || query.contains("wxampic") {
            return "jpg";
        }
        return "mp4";
    }
    if path.contains("play")
        || path.contains("video")
        || path.contains("stream")
        || path.contains("media")
        || path.contains("download")
    {
        return "mp4";
    }
    if path.contains("image")
        || path.contains("cover")
        || path.contains("thumb")
        || path.contains("pic")
    {
        return "jpg";
    }
    "bin"
}

fn extension_from_path_segment(path: &str) -> Option<&'static str> {
    let segment = path.rsplit('/').next().unwrap_or("");
    let (name, ext) = segment.rsplit_once('.')?;
    if name.is_empty() || ext.is_empty() || ext.len() > 5 {
        return None;
    }
    Some(match ext {
        "mp4" | "m4v" | "mov" => "mp4",
        "m4s" | "mpd" => "m4s",
        "flv" => "flv",
        "webm" => "webm",
        "mkv" => "mkv",
        "mpeg" | "mpg" => "mpg",
        "jpg" | "jpeg" => "jpg",
        "png" => "png",
        "webp" => "webp",
        "gif" => "gif",
        "avif" => "avif",
        "heic" | "heif" => "heic",
        "ts" => "ts",
        "mp3" => "mp3",
        "m4a" => "m4a",
        "aac" => "aac",
        "ogg" | "oga" | "ogv" => "ogg",
        _ => return None,
    })
}

/// Maps a supported `Content-Type` to a file extension.
pub(super) fn extension_from_content_type(value: &str) -> Option<&'static str> {
    let mime = value
        .split(';')
        .next()
        .unwrap_or(value)
        .trim()
        .to_ascii_lowercase();
    Some(match mime.as_str() {
        "video/mp4" | "application/mp4" => "mp4",
        "video/mpeg" => "mpg",
        "video/mp2t" => "ts",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/x-flv" | "video/flv" => "flv",
        "video/quicktime" => "mp4",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/avif" => "avif",
        "image/heic" | "image/heif" => "heic",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" => "m4a",
        "audio/aac" => "aac",
        "audio/ogg" | "video/ogg" | "application/ogg" => "ogg",
        _ => return None,
    })
}

/// Replaces a provisional `bin` extension.
pub(super) fn path_with_better_extension(path: PathBuf, preferred: &str) -> PathBuf {
    if preferred.is_empty() || preferred == "bin" {
        return path;
    }
    let current = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("bin");
    if current == "bin" {
        path.with_extension(preferred)
    } else {
        path
    }
}

/// Returns the append offset, zero for restart, or `None` for rejection.
pub(super) fn effective_resume_offset(requested: u64, status: reqwest::StatusCode) -> Option<u64> {
    use reqwest::StatusCode;
    if requested == 0 {
        return Some(0);
    }
    if status == StatusCode::PARTIAL_CONTENT {
        return Some(requested);
    }
    if status == StatusCode::OK {
        return Some(0);
    }
    None
}

#[cfg(unix)]
pub(super) fn ensure_free_disk_space(directory: &Path, pending_write_bytes: u64) -> Result<()> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};

    let path = CString::new(directory.as_os_str().as_bytes()).map_err(|_| Error::Storage {
        path: directory.to_owned(),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            crate::i18n::t("media.dl.path_nul"),
        ),
    })?;
    let mut statistics = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is NUL-terminated and `statistics` is valid writable storage.
    if unsafe { libc::statvfs(path.as_ptr(), statistics.as_mut_ptr()) } != 0 {
        return Err(Error::Storage {
            path: directory.to_owned(),
            source: std::io::Error::last_os_error(),
        });
    }
    // SAFETY: `statvfs` succeeded, so `statistics` is initialized.
    let statistics = unsafe { statistics.assume_init() };
    let block_size = if statistics.f_frsize == 0 {
        statistics.f_bsize
    } else {
        statistics.f_frsize
    };
    let available_bytes = u128::from(statistics.f_bavail) * u128::from(block_size);
    if !disk_space_is_sufficient(available_bytes, pending_write_bytes) {
        return Err(Error::Storage {
            path: directory.to_owned(),
            source: std::io::Error::other(crate::i18n::t("media.dl.disk_space_insufficient")),
        });
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn disk_space_is_sufficient(available_bytes: u128, pending_write_bytes: u64) -> bool {
    let required_bytes = u128::from(MIN_FREE_DISK_BYTES.saturating_add(pending_write_bytes));
    available_bytes >= required_bytes
}

#[cfg(not(unix))]
pub(super) fn ensure_free_disk_space(_directory: &Path, _pending_write_bytes: u64) -> Result<()> {
    Ok(())
}

/// Runs [`ensure_free_disk_space`] off the Tokio async worker thread.
pub(super) async fn ensure_free_disk_space_async(
    directory: PathBuf,
    pending_write_bytes: u64,
) -> Result<()> {
    let storage_path = directory.clone();
    tokio::task::spawn_blocking(move || ensure_free_disk_space(&directory, pending_write_bytes))
        .await
        .map_err(|error| Error::Storage {
            path: storage_path,
            source: std::io::Error::other(crate::i18n::tf(
                "media.dl.bg_file_op_failed",
                &[("error", &error.to_string())],
            )),
        })?
}

/// Writes `data` at exact byte `offset` in `file` without modifying the file cursor.
#[cfg(unix)]
pub(super) fn write_all_at_offset(file: &File, offset: u64, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.write_all_at(data, offset)
}

/// Writes `data` at exact byte `offset` in `file` without modifying the file cursor.
#[cfg(windows)]
pub(super) fn write_all_at_offset(
    file: &File,
    mut offset: u64,
    mut data: &[u8],
) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !data.is_empty() {
        let written = file.seek_write(data, offset)?;
        if written == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "failed to write whole buffer at offset",
            ));
        }
        offset = offset.saturating_add(written as u64);
        data = &data[written..];
    }
    Ok(())
}

pub(super) async fn create_private_file(path: PathBuf) -> Result<PendingFile> {
    let storage_path = path.clone();
    tokio::task::spawn_blocking(move || {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        options.open(&path).map(|file| PendingFile::new(path, file))
    })
    .await
    .map_err(|error| Error::Storage {
        path: storage_path.clone(),
        source: std::io::Error::other(crate::i18n::tf(
            "media.dl.bg_file_op_failed",
            &[("error", &error.to_string())],
        )),
    })?
    .map_err(|source| Error::Storage {
        path: storage_path,
        source,
    })
}

pub(super) async fn open_private_file_append(
    path: PathBuf,
    expected_length: u64,
) -> Result<PendingFile> {
    let storage_path = path.clone();
    tokio::task::spawn_blocking(move || {
        let mut options = OpenOptions::new();
        options.write(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(std::io::Error::other(crate::i18n::t(
                "media.dl.dest_not_regular",
            )));
        }
        if metadata.len() != expected_length {
            // Between the resume check and this open the partial changed.
            return Err(std::io::Error::other(crate::i18n::t(
                "media.dl.resume_changed",
            )));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 {
                return Err(std::io::Error::other(crate::i18n::t(
                    "media.dl.dest_multi_hardlink",
                )));
            }
            if !is_trusted_own_file(&metadata) {
                return Err(std::io::Error::other(crate::i18n::t(
                    "media.dl.resume_untrusted",
                )));
            }
        }
        Ok(PendingFile::new(path, file))
    })
    .await
    .map_err(|error| Error::Storage {
        path: storage_path.clone(),
        source: std::io::Error::other(crate::i18n::tf(
            "media.dl.bg_file_op_failed",
            &[("error", &error.to_string())],
        )),
    })?
    .map_err(|source| Error::Storage {
        path: storage_path,
        source,
    })
}

pub(super) fn enforce_disk_write_budget(
    directory: &Path,
    disk_write_budget: &Arc<DiskWriteBudget>,
    chunk_bytes: u64,
    checked_disk_space: &mut bool,
) -> Result<()> {
    let prev = disk_write_budget
        .unchecked_bytes
        .fetch_add(chunk_bytes, Ordering::Relaxed);
    let projected_bytes = prev.saturating_add(chunk_bytes);
    let check_disk_space =
        !*checked_disk_space || prev == 0 || projected_bytes > DISK_CHECK_INTERVAL_BYTES;
    if check_disk_space {
        ensure_free_disk_space(directory, DISK_CHECK_INTERVAL_BYTES.max(chunk_bytes))?;
        disk_write_budget
            .unchecked_bytes
            .store(0, Ordering::Relaxed);
        *checked_disk_space = true;
    }
    Ok(())
}

/// Async-safe variant of [`enforce_disk_write_budget`] that only hops to
/// `spawn_blocking` when the unchecked byte interval is reached.
pub(super) async fn enforce_disk_write_budget_async(
    directory: &Path,
    disk_write_budget: &Arc<DiskWriteBudget>,
    chunk_bytes: u64,
    checked_disk_space: &mut bool,
) -> Result<()> {
    let prev = disk_write_budget
        .unchecked_bytes
        .fetch_add(chunk_bytes, Ordering::Relaxed);
    let projected_bytes = prev.saturating_add(chunk_bytes);
    let check_disk_space =
        !*checked_disk_space || prev == 0 || projected_bytes > DISK_CHECK_INTERVAL_BYTES;
    if check_disk_space {
        ensure_free_disk_space_async(
            directory.to_path_buf(),
            DISK_CHECK_INTERVAL_BYTES.max(chunk_bytes),
        )
        .await?;
        disk_write_budget
            .unchecked_bytes
            .store(0, Ordering::Relaxed);
        *checked_disk_space = true;
    }
    Ok(())
}

pub(super) fn write_chunks<T: AsRef<[u8]>>(
    mut pending_file: PendingFile,
    receiver: &mut mpsc::Receiver<T>,
    mut progress_reporter: Option<ProgressReporter>,
    disk_write_budget: Arc<DiskWriteBudget>,
    initial_bytes: u64,
) -> Result<WrittenMedia> {
    let mut bytes = initial_bytes;
    let mut checked_disk_space = false;

    while let Some(chunk) = receiver.blocking_recv() {
        let buffer = chunk.as_ref();
        let next_bytes = bytes
            .checked_add(buffer.len() as u64)
            .ok_or_else(|| Error::Download(crate::i18n::t("media.dl.size_overflow").into()))?;

        let chunk_bytes = buffer.len() as u64;
        let parent = pending_file.path.parent().ok_or_else(|| Error::Storage {
            path: pending_file.path.clone(),
            source: std::io::Error::other(crate::i18n::t("media.dl.no_parent_dir")),
        })?;
        enforce_disk_write_budget(
            parent,
            &disk_write_budget,
            chunk_bytes,
            &mut checked_disk_space,
        )?;

        let write_path = pending_file.path.clone();
        pending_file
            .writer_mut()?
            .write_all(buffer)
            .map_err(|source| Error::Storage {
                path: write_path,
                source,
            })?;
        bytes = next_bytes;
        if let Some(reporter) = &mut progress_reporter {
            reporter.report_intermediate(bytes);
        }
    }

    let (media, disk_bytes) = pending_file.finish(bytes)?;
    Ok(WrittenMedia {
        media,
        disk_bytes,
        progress_reporter,
    })
}

pub(super) struct WrittenMedia {
    pub(super) media: DownloadedMedia,
    pub(super) disk_bytes: u64,
    pub(super) progress_reporter: Option<ProgressReporter>,
}

pub(super) struct PendingFile {
    path: PathBuf,
    writer: Option<BufWriter<File>>,
    armed: bool,
    path_claim: Option<Arc<PathClaim>>,
}

impl PendingFile {
    pub(super) fn new(path: PathBuf, file: File) -> Self {
        Self {
            path,
            writer: Some(BufWriter::with_capacity(FILE_WRITE_BUFFER_BYTES, file)),
            armed: true,
            path_claim: None,
        }
    }

    pub(super) fn with_path_claim(mut self, path_claim: Option<Arc<PathClaim>>) -> Self {
        self.path_claim = path_claim;
        self
    }

    pub(super) fn into_std_file(mut self) -> Result<File> {
        let writer = self
            .writer
            .take()
            .ok_or_else(|| Error::Download(crate::i18n::t("media.dl.temp_closed").to_owned()))?;
        let file = writer.into_inner().map_err(|err| Error::Storage {
            path: self.path.clone(),
            source: err.into_error(),
        })?;
        self.armed = false;
        Ok(file)
    }

    fn writer_mut(&mut self) -> Result<&mut BufWriter<File>> {
        self.writer
            .as_mut()
            .ok_or_else(|| Error::Download(crate::i18n::t("media.dl.temp_closed").to_owned()))
    }

    fn finish(mut self, bytes: u64) -> Result<(DownloadedMedia, u64)> {
        let path = self.path.clone();
        let writer = self
            .writer
            .take()
            .ok_or_else(|| Error::Download(crate::i18n::t("media.dl.temp_closed").to_owned()))?;
        let file = writer.into_inner().map_err(|err| Error::Storage {
            path: path.clone(),
            source: err.into_error(),
        })?;
        let disk_bytes = file
            .metadata()
            .map_err(|source| Error::Storage {
                path: path.clone(),
                source,
            })?
            .len();
        drop(file);
        self.armed = false;
        Ok((
            DownloadedMedia::new(path, bytes).with_path_claim(self.path_claim.take()),
            disk_bytes,
        ))
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        drop(self.writer.take());
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}
