//! Resolve and download subcommands.

use std::io;
use std::path::{Path, PathBuf};

use mogu::{
    MediaSource, ResolvedPost, Result,
    media::{DownloadedMedia, MediaDownloader},
};
use url::Url;

use crate::{
    args::Prefer,
    config::{self, build_kit},
    output::{print_post_json, print_post_summary, stream_post_header, stream_post_summary},
    select,
    sources::{
        self, DownloadPlan, download_plan, is_independent_set, requested_source_index,
        select_sources,
    },
    ui::{self, Spinner},
};

pub async fn resolve(input: &str, json: bool) -> Result<()> {
    let kit = build_kit()?;
    let spinner = if ui::interactive(json) {
        Some(Spinner::start("Resolving…"))
    } else {
        None
    };

    let post = match kit.resolve_text(input).await {
        Ok(post) => post,
        Err(error) => {
            if let Some(spinner) = spinner {
                spinner.finish_err("Failed", "resolve").await;
            }
            return Err(error);
        }
    };

    if let Some(spinner) = spinner {
        spinner.finish_silent().await;
    }

    if json {
        print_post_json(&post)?;
    } else if ui::interactive(json) {
        stream_post_summary(&post).await;
    } else {
        print_post_summary(&post);
    }
    Ok(())
}

pub async fn download(
    input: &str,
    output: Option<PathBuf>,
    prefer: Prefer,
    source: Option<usize>,
    first_only: bool,
    force: bool,
    json: bool,
) -> Result<()> {
    let kit = build_kit()?;
    let human = ui::interactive(json);

    let resolve_spin = if human {
        Some(Spinner::start("Resolving…"))
    } else {
        None
    };
    let post = match kit.resolve_text(input).await {
        Ok(post) => post,
        Err(error) => {
            if let Some(spinner) = resolve_spin {
                spinner.finish_err("Failed", "resolve").await;
            }
            return Err(error);
        }
    };
    if let Some(spinner) = resolve_spin {
        spinner.finish_silent().await;
    }

    if human {
        stream_post_header(&post).await;
    }

    let dir = output.unwrap_or_else(config::default_output_dir);
    let mut downloader = kit.media_downloader_for(&post, &dir)?;
    if force {
        downloader = downloader.with_skip_existing(false);
    }

    let all_sources: Vec<&MediaSource> = post.media_sources().collect();
    let multi_media = is_independent_set(post.kind) && source.is_none() && !first_only;

    // Prompt only when the source is not pinned.
    let chosen: Vec<(usize, &MediaSource)> =
        if human && source.is_none() && !first_only && all_sources.len() > 1 {
            let table = select::source_option_table(&all_sources);
            let header = Some(table.header.as_str());
            let picked = if multi_media {
                let indices = select::pick_many(&table.rows, true, header)?;
                match indices {
                    Some(idxs) => idxs,
                    None => {
                        ui::err("Cancelled", "未選擇任何源");
                        return Ok(());
                    }
                }
            } else {
                let default = match prefer {
                    Prefer::Best => 0,
                    Prefer::Smallest => all_sources.len().saturating_sub(1),
                };
                match select::pick_one(&table.rows, default, header)? {
                    Some(idx) => vec![idx],
                    None => {
                        ui::err("Cancelled", "未選擇任何源");
                        return Ok(());
                    }
                }
            };
            ui::ok(
                "Selected",
                format!(
                    "{} 個來源  ·  {}",
                    picked.len(),
                    picked
                        .iter()
                        .map(|i| format!("[{}]", i + 1))
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
            );
            picked
                .into_iter()
                .map(|index| (index, all_sources[index]))
                .collect()
        } else if multi_media {
            all_sources.into_iter().enumerate().collect()
        } else {
            let selected_index = requested_source_index(post.kind, source, first_only);
            select_sources(&post, prefer, selected_index)?
        };

    if chosen.is_empty() {
        return Err(mogu::Error::MediaUnavailable);
    }

    let plan = download_plan(&post, &chosen)?;
    if let DownloadPlan::Independent(units) = &plan {
        return download_many(human, &post, &downloader, units, json, &dir).await;
    }

    // One file: a pinned source, the first item, or a video with fallbacks.
    let DownloadPlan::Playable(sequence, sources) = plan else {
        unreachable!("independent plans return above")
    };
    let download_spin = if human {
        Some(Spinner::start("Downloading…"))
    } else {
        None
    };
    let label = download_spin.as_ref().map(|spinner| spinner.label());
    let media = downloader
        .download_playable_indexed_with_progress(
            sources.iter().copied(),
            sequence,
            move |progress| {
                if let Some(label) = &label {
                    label.set(ui::download_progress_label(
                        "Downloading…",
                        progress.percent,
                        progress.downloaded_bytes,
                        progress.total_bytes,
                    ));
                }
            },
        )
        .await;
    let media = match media {
        Ok(media) => media,
        Err(error) => {
            if let Some(spinner) = download_spin {
                spinner.finish_err("Failed", "download").await;
            }
            return Err(error);
        }
    };
    let skipped = media.skipped;
    let bytes = media.bytes;
    let path = media.keep();

    if let Some(spinner) = download_spin {
        let action = if skipped { "Already saved" } else { "Saved" };
        spinner
            .finish_ok(
                action,
                format!("{}  ·  {}", path.display(), ui::format_bytes(bytes)),
            )
            .await;
    }
    let local_images = path
        .file_name()
        .map(|name| vec![(&sources[0].url, name.to_string_lossy().into_owned())])
        .unwrap_or_default();
    let files = [(path.as_path(), bytes, skipped)];
    finish_with_sidecar(human, json, &post, &dir, &local_images, &files)
}

/// Writes the Markdown sidecar, then reports the saved files.
///
/// The media are already on disk when the sidecar is attempted, so a sidecar
/// failure still reports them before surfacing the error: a script must be
/// able to find what was saved even when the run exits non-zero.
fn finish_with_sidecar(
    human: bool,
    json: bool,
    post: &ResolvedPost,
    directory: &Path,
    local_images: &[(&Url, String)],
    files: &[(&Path, u64, bool)],
) -> Result<()> {
    match write_article_markdown(post, directory, local_images) {
        Ok(text_path) => report_results(human, json, post, files, &text_path),
        Err(error) => {
            let _ = report_results(human, json, post, files, &None);
            Err(error)
        }
    }
}

fn report_results(
    human: bool,
    json: bool,
    post: &ResolvedPost,
    files: &[(&Path, u64, bool)],
    text_path: &Option<PathBuf>,
) -> Result<()> {
    if json {
        let files: Vec<(PathBuf, u64, bool)> = files
            .iter()
            .map(|(path, bytes, skipped)| ((*path).to_path_buf(), *bytes, *skipped))
            .collect();
        print_download_json(post, &files, text_path)
    } else if !human {
        print_saved_files(files, text_path);
        Ok(())
    } else if let Some(text_path) = text_path {
        ui::ok("text", text_path.display().to_string());
        Ok(())
    } else {
        Ok(())
    }
}

/// Prints the machine-friendly result: one `saved`/`exists` line per file.
///
/// The post summary is deliberately left out. Its source rows carry signed
/// media URLs, which must not end up in redirected output and captured logs;
/// `mogu resolve` is the command that reports them.
fn print_saved_files(files: &[(&Path, u64, bool)], text_path: &Option<PathBuf>) {
    let mut stdout = io::stdout().lock();
    let _ = write_saved_files(&mut stdout, files, text_path.as_deref());
}

fn write_saved_files(
    writer: &mut impl io::Write,
    files: &[(&Path, u64, bool)],
    text_path: Option<&Path>,
) -> io::Result<()> {
    for (path, bytes, skipped) in files {
        let verb = if *skipped { "exists" } else { "saved" };
        writeln!(writer, "{verb}: {} ({} bytes)", path.display(), bytes)?;
    }
    if let Some(text_path) = text_path {
        writeln!(writer, "text: {}", text_path.display())?;
    }
    Ok(())
}

async fn download_many(
    human: bool,
    post: &ResolvedPost,
    downloader: &MediaDownloader,
    units: &[(u32, sources::DownloadSources<'_>)],
    json: bool,
    directory: &Path,
) -> Result<()> {
    let total_files = units.len();
    let download_spin = if human {
        Some(Spinner::start(format!("Downloading  1/{total_files}…")))
    } else {
        None
    };

    let mut downloads = Vec::with_capacity(total_files);
    for (file_index, (sequence, sources)) in units.iter().enumerate() {
        let file_no = file_index + 1;
        let label = download_spin.as_ref().map(|spinner| {
            let label = spinner.label();
            label.set(format!("Downloading  {file_no}/{total_files}…"));
            label
        });
        let label_prefix = format!("Downloading  {file_no}/{total_files}");
        let media_result = downloader
            .download_playable_indexed_with_progress(
                sources.iter().copied(),
                *sequence,
                move |progress| {
                    if let Some(label) = &label {
                        label.set(ui::download_progress_label(
                            &label_prefix,
                            progress.percent,
                            progress.downloaded_bytes,
                            progress.total_bytes,
                        ));
                    }
                },
            )
            .await;
        let media = match media_result {
            Ok(media) => media,
            Err(error) => {
                if let Some(spinner) = download_spin {
                    spinner.finish_err("Failed", "download").await;
                }
                cleanup_new_downloads(&mut downloads).await;
                return Err(error);
            }
        };
        downloads.push(media);
    }

    let paths: Vec<(PathBuf, u64, bool)> = downloads
        .into_iter()
        .map(|media| {
            let bytes = media.bytes;
            let was_skipped = media.skipped;
            (media.keep(), bytes, was_skipped)
        })
        .collect();

    if let Some(spinner) = download_spin {
        let skipped = paths.iter().filter(|(_, _, skipped)| *skipped).count();
        let total = paths
            .iter()
            .fold(0_u64, |total, (_, bytes, _)| total.saturating_add(*bytes));
        let (action, detail) = if skipped == paths.len() {
            (
                "Already saved",
                format!("{} files  ·  {}", paths.len(), ui::format_bytes(total)),
            )
        } else if skipped > 0 {
            (
                "Saved",
                format!(
                    "{} files ({} present)  ·  {}",
                    paths.len(),
                    skipped,
                    ui::format_bytes(total)
                ),
            )
        } else {
            (
                "Saved",
                format!("{} files  ·  {}", paths.len(), ui::format_bytes(total)),
            )
        };
        spinner.finish_ok(action, detail).await;
    }
    let local_images = units
        .iter()
        .zip(&paths)
        .filter_map(|((_, sources), (path, _, _))| {
            path.file_name()
                .map(|name| (&sources[0].url, name.to_string_lossy().into_owned()))
        })
        .collect::<Vec<_>>();
    let files: Vec<(&Path, u64, bool)> = paths
        .iter()
        .map(|(path, bytes, skipped)| (path.as_path(), *bytes, *skipped))
        .collect();
    finish_with_sidecar(human, json, post, directory, &local_images, &files)
}

/// Prints a stable download result with one entry per saved file.
fn print_download_json(
    post: &ResolvedPost,
    files: &[(PathBuf, u64, bool)],
    content_path: &Option<PathBuf>,
) -> Result<()> {
    let value = serde_json::json!({
        "platform": post.platform,
        "post_id": post.post_id,
        "title": post.display_title(),
        "kind": post.kind,
        "canonical_url": post.canonical_url.as_str(),
        "cover_url": post.cover_url.as_ref().map(|url| url.as_str().to_owned()),
        "file_stem": post.download_file_stem(),
        "source_count": post.media_sources().count(),
        "content_path": content_path,
        "files": files.iter().map(|(path, bytes, skipped)| serde_json::json!({
            "path": path,
            "bytes": bytes,
            "skipped": skipped,
        })).collect::<Vec<_>>(),
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&value).map_err(mogu::Error::Serialization)?
    );
    Ok(())
}

/// Writes the article body as a private Markdown sidecar next to the media.
/// Downloaded images are rewritten from their remote URLs to local filenames.
fn write_article_markdown(
    post: &ResolvedPost,
    directory: &Path,
    local_images: &[(&Url, String)],
) -> Result<Option<PathBuf>> {
    let Some(content) = post.content.as_deref() else {
        return Ok(None);
    };
    std::fs::create_dir_all(directory).map_err(|source| mogu::Error::Storage {
        path: directory.to_owned(),
        source,
    })?;
    let path = directory.join(format!("{}.md", post.download_file_stem()));
    let mut body = String::with_capacity(content.len() + 64);
    body.push_str("# ");
    body.push_str(&post.display_title());
    body.push_str("\n\n");
    body.push_str(content);
    // Replace longest URLs first so URLs sharing a prefix cannot partially
    // clobber each other. Images that were not downloaded keep their URL.
    let mut replacements = local_images.to_vec();
    replacements.sort_by_key(|(url, _)| std::cmp::Reverse(url.as_str().len()));
    for (url, name) in replacements {
        body = body.replace(url.as_str(), &name);
    }
    body.push('\n');
    write_private_file(&path, body.as_bytes())?;
    Ok(Some(path))
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    // The library writer replaces the path through a rename, which would
    // swallow a user-managed link; refuse those instead of touching them.
    if std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err(mogu::Error::Storage {
            path: path.to_owned(),
            source: std::io::Error::other("文字檔是符號連結，拒絕覆寫"),
        });
    }
    mogu::write_private_file(path, bytes).map_err(|source| mogu::Error::Storage {
        path: path.to_owned(),
        source,
    })
}

async fn cleanup_new_downloads(downloads: &mut Vec<DownloadedMedia>) {
    for media in downloads.drain(..) {
        if let Err(error) = media.cleanup().await {
            tracing::warn!(
                path = %media.path.display(),
                %error,
                "failed to clean up a partial multi-file download"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_saved_files_prints_text_sidecar_once() {
        let mut output = Vec::new();
        let files = [
            (Path::new("/tmp/a.jpg"), 100, false),
            (Path::new("/tmp/b.jpg"), 200, true),
        ];
        write_saved_files(&mut output, &files, Some(Path::new("/tmp/post.md"))).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "saved: /tmp/a.jpg (100 bytes)\nexists: /tmp/b.jpg (200 bytes)\ntext: /tmp/post.md\n"
        );
    }

    #[test]
    fn writes_article_markdown_with_local_images_and_private_permissions() {
        use mogu::{MediaSourceKind, PlatformId, VideoCodec};
        use url::Url;

        let directory =
            std::env::temp_dir().join(format!("mogu-article-text-{}", uuid::Uuid::new_v4()));
        let image_url =
            Url::parse("https://mmbiz.qpic.cn/mmbiz_jpg/example/640?wx_fmt=jpeg&from=appmsg")
                .unwrap();
        let source = MediaSource {
            url: image_url.clone(),
            codec: VideoCodec::Unknown,
            provenance: MediaSourceKind::Direct,
            width: None,
            height: None,
            size_hint: None,
            decode_key: None,
            label: None,
            bitrate_bps: None,
        };
        let post = ResolvedPost::new_image_set(
            PlatformId::WeixinArticle,
            "post-id",
            Url::parse("https://mp.weixin.qq.com/s/Example123").unwrap(),
            Some("文章標題".into()),
            None,
            vec![source],
        )
        .unwrap()
        .with_content(Some(format!("正文內容\n\n![圖片]({image_url})\n\n結尾")));

        let local_images = [(&image_url, "WeixinArticle_post-id.jpg".to_owned())];
        let path = write_article_markdown(&post, &directory, &local_images)
            .unwrap()
            .expect("expected a Markdown sidecar");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# 文章標題\n\n正文內容\n\n![圖片](WeixinArticle_post-id.jpg)\n\n結尾\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        // A rewrite replaces the sidecar and leaves no temporary behind.
        let path = write_article_markdown(&post, &directory, &[])
            .unwrap()
            .expect("expected a Markdown sidecar");
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains(image_url.as_str())
        );
        let entries = std::fs::read_dir(&directory).unwrap().count();
        assert_eq!(entries, 1);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn sidecar_writer_refuses_to_replace_a_symlink() {
        let directory =
            std::env::temp_dir().join(format!("mogu-article-link-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let target = directory.join("notes.md");
        std::fs::write(&target, "KEEP\n").unwrap();
        let link = directory.join("sidecar.md");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(write_private_file(&link, b"new").is_err());

        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "KEEP\n");
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
