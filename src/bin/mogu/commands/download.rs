//! Resolve and download subcommands.

use std::path::{Path, PathBuf};

use mogu::{
    ContentKind, MediaSource, ResolvedPost, Result,
    media::{DownloadedMedia, MediaDownloader},
};
use url::Url;

use crate::{
    args::Prefer,
    config::{self, build_kit},
    output::{print_post_json, print_post_summary, stream_post_header, stream_post_summary},
    select,
    sources::{is_independent_set, requested_source_index, select_sources},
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

    // Independent sets are images or mixed media; video variants are fallbacks.
    let strategy = download_strategy(post.kind, chosen.len(), chosen[0].0)?;
    if strategy == DownloadStrategy::IndependentSet {
        return download_many(human, &post, &downloader, &chosen, json, &dir).await;
    }

    let sources = chosen;
    let download_spin = if human {
        Some(Spinner::start("Downloading…"))
    } else {
        None
    };
    let media = if let Some(spinner) = download_spin.as_ref() {
        let label = spinner.label();
        let on_progress = move |progress: mogu::media::DownloadProgress| {
            label.set(ui::download_progress_label(
                progress.percent,
                progress.downloaded_bytes,
                progress.total_bytes,
            ));
        };
        let result = match strategy {
            DownloadStrategy::IndexedSingle(sequence) => {
                downloader
                    .download_indexed_with_progress(sources[0].1, sequence, on_progress)
                    .await
            }
            DownloadStrategy::PlayableFallback => {
                downloader
                    .download_playable_with_progress(
                        sources.iter().map(|(_, source)| *source),
                        on_progress,
                    )
                    .await
            }
            DownloadStrategy::IndependentSet => unreachable!("handled above"),
        };
        match result {
            Ok(media) => media,
            Err(error) => {
                if let Some(spinner) = download_spin {
                    spinner.finish_err("Failed", "download").await;
                }
                return Err(error);
            }
        }
    } else {
        match strategy {
            DownloadStrategy::IndexedSingle(sequence) => {
                downloader.download_indexed(sources[0].1, sequence).await?
            }
            DownloadStrategy::PlayableFallback => {
                downloader
                    .download_playable(sources.iter().map(|(_, source)| *source))
                    .await?
            }
            DownloadStrategy::IndependentSet => unreachable!("handled above"),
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
    let local_images = sources
        .first()
        .and_then(|(_, source)| {
            path.file_name()
                .map(|name| vec![(&source.url, name.to_string_lossy().into_owned())])
        })
        .unwrap_or_default();
    let text_path = write_article_markdown(&post, &dir, &local_images)?;
    if human && let Some(text_path) = &text_path {
        ui::ok("text", text_path.display().to_string());
    }

    if json {
        let files = [(path.clone(), bytes, skipped)];
        print_download_json(&post, &files, &text_path)?;
    } else if !human {
        print_post_summary(&post);
        let verb = if skipped { "exists" } else { "saved" };
        println!("{verb}: {} ({} bytes)", path.display(), bytes);
        if let Some(text_path) = &text_path {
            println!("text: {}", text_path.display());
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DownloadStrategy {
    IndependentSet,
    IndexedSingle(u32),
    PlayableFallback,
}

fn download_strategy(
    kind: ContentKind,
    source_count: usize,
    source_index: usize,
) -> Result<DownloadStrategy> {
    if !is_independent_set(kind) {
        return Ok(DownloadStrategy::PlayableFallback);
    }
    if source_count > 1 {
        return Ok(DownloadStrategy::IndependentSet);
    }
    let sequence = u32::try_from(source_index)
        .map_err(|_| mogu::Error::Config("媒體源序號超出支援範圍".to_owned()))?;
    Ok(DownloadStrategy::IndexedSingle(sequence))
}

async fn download_many(
    human: bool,
    post: &ResolvedPost,
    downloader: &MediaDownloader,
    sources: &[(usize, &MediaSource)],
    json: bool,
    directory: &Path,
) -> Result<()> {
    let total_files = sources.len();
    let download_spin = if human {
        Some(Spinner::start(format!("Downloading  1/{total_files}…")))
    } else {
        None
    };

    let mut downloads = Vec::with_capacity(total_files);
    let mut skipped = 0usize;
    for (download_index, &(source_index, media_source)) in sources.iter().enumerate() {
        let file_no = download_index + 1;
        let sequence = u32::try_from(source_index)
            .map_err(|_| mogu::Error::Config("媒體源數量超出支援範圍".into()))?;
        let media_result = if let Some(spinner) = download_spin.as_ref() {
            let label = spinner.label();
            label.set(format!("Downloading  {file_no}/{total_files}…"));
            let label_prefix = format!("Downloading  {file_no}/{total_files}");
            downloader
                .download_indexed_with_progress(media_source, sequence, move |progress| {
                    label.set(format!(
                        "{label_prefix}  {:>3}%  ·  {} / {}",
                        progress.percent,
                        ui::format_bytes(progress.downloaded_bytes),
                        ui::format_bytes(progress.total_bytes)
                    ));
                })
                .await
        } else {
            downloader.download_indexed(media_source, sequence).await
        };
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
        if media.skipped {
            skipped += 1;
        }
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
    let local_images = sources
        .iter()
        .zip(&paths)
        .filter_map(|((_, source), (path, _, _))| {
            path.file_name()
                .map(|name| (&source.url, name.to_string_lossy().into_owned()))
        })
        .collect::<Vec<_>>();
    let text_path = write_article_markdown(post, directory, &local_images)?;
    if human && let Some(text_path) = &text_path {
        ui::ok("text", text_path.display().to_string());
    }

    if json {
        print_download_json(post, &paths, &text_path)?;
    } else if !human {
        print_post_summary(post);
        for (path, bytes, was_skipped) in &paths {
            let verb = if *was_skipped { "exists" } else { "saved" };
            println!("{verb}: {} ({} bytes)", path.display(), bytes);
        }
        if let Some(text_path) = &text_path {
            println!("text: {}", text_path.display());
        }
    }
    Ok(())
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
    use std::{io::Write as _, os::unix::fs::OpenOptionsExt};

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|source| mogu::Error::Storage {
            path: path.to_owned(),
            source,
        })?;
    file.write_all(bytes)
        .and_then(|()| file.flush())
        .map_err(|source| mogu::Error::Storage {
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
    fn preserves_the_selected_index_for_single_images() {
        assert_eq!(
            download_strategy(ContentKind::ImageSet, 3, 0).unwrap(),
            DownloadStrategy::IndependentSet
        );
        assert_eq!(
            download_strategy(ContentKind::ImageSet, 1, 7).unwrap(),
            DownloadStrategy::IndexedSingle(7)
        );
        assert_eq!(
            download_strategy(ContentKind::Video, 3, 7).unwrap(),
            DownloadStrategy::PlayableFallback
        );
        assert_eq!(
            download_strategy(ContentKind::Mixed, 3, 0).unwrap(),
            DownloadStrategy::IndependentSet
        );
        assert_eq!(
            download_strategy(ContentKind::Mixed, 1, 4).unwrap(),
            DownloadStrategy::IndexedSingle(4)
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
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
