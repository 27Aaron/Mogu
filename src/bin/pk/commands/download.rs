//! Resolve and download subcommands.

use std::path::PathBuf;

use parse_kit::{
    ContentKind, MediaSource, ResolvedPost, Result,
    media::{DownloadedMedia, MediaDownloader},
};

use crate::{
    args::Prefer,
    config::{self, build_kit},
    output::{print_post_json, print_post_summary, stream_post_header, stream_post_summary},
    select,
    sources::{requested_source_index, select_sources},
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
    let multi_image = post.kind == ContentKind::ImageSet && source.is_none() && !first_only;

    // Prompt only when the source is not pinned.
    let chosen: Vec<(usize, &MediaSource)> =
        if human && source.is_none() && !first_only && all_sources.len() > 1 {
            let table = select::source_option_table(&all_sources);
            let header = Some(table.header.as_str());
            let picked = if multi_image {
                let indices = select::pick_many(&table.rows, true, header)?;
                match indices {
                    Some(idxs) => idxs,
                    None => {
                        ui::err("Cancelled", "未选择任何源");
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
                        ui::err("Cancelled", "未选择任何源");
                        return Ok(());
                    }
                }
            };
            ui::ok(
                "Selected",
                format!(
                    "{} 路  ·  {}",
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
        } else if multi_image {
            all_sources.into_iter().enumerate().collect()
        } else {
            let selected_index = requested_source_index(post.kind, source, first_only);
            select_sources(&post, prefer, selected_index)?
        };

    if chosen.is_empty() {
        return Err(parse_kit::Error::MediaUnavailable);
    }

    // Images are independent; video variants are fallbacks.
    let strategy = download_strategy(post.kind, chosen.len(), chosen[0].0)?;
    if strategy == DownloadStrategy::IndependentSet {
        return download_many(human, &post, &downloader, &chosen, json).await;
    }

    let sources = chosen;
    let download_spin = if human {
        Some(Spinner::start("Downloading…"))
    } else {
        None
    };
    let media = if let Some(spinner) = download_spin.as_ref() {
        let label = spinner.label();
        let on_progress = move |progress: parse_kit::media::DownloadProgress| {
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

    if json {
        println!(
            "{}",
            serde_json::json!({
                "platform": post.platform,
                "post_id": post.post_id,
                "title": post.display_title(),
                "path": path,
                "bytes": bytes,
                "skipped": skipped,
                "source_count": post.media_sources().count(),
            })
        );
    } else if !human {
        print_post_summary(&post);
        let verb = if skipped { "exists" } else { "saved" };
        println!("{verb}: {} ({} bytes)", path.display(), bytes);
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
    if kind != ContentKind::ImageSet {
        return Ok(DownloadStrategy::PlayableFallback);
    }
    if source_count > 1 {
        return Ok(DownloadStrategy::IndependentSet);
    }
    let sequence = u32::try_from(source_index)
        .map_err(|_| parse_kit::Error::Config("媒体源序号超出支持范围".to_owned()))?;
    Ok(DownloadStrategy::IndexedSingle(sequence))
}

async fn download_many(
    human: bool,
    post: &ResolvedPost,
    downloader: &MediaDownloader,
    sources: &[(usize, &MediaSource)],
    json: bool,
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
            .map_err(|_| parse_kit::Error::Config("媒体源数量超出支持范围".into()))?;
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

    if json {
        println!(
            "{}",
            serde_json::json!({
                "platform": post.platform,
                "post_id": post.post_id,
                "title": post.display_title(),
                "kind": post.kind,
                "files": paths.iter().map(|(p, b, s)| serde_json::json!({
                    "path": p,
                    "bytes": b,
                    "skipped": s,
                })).collect::<Vec<_>>(),
            })
        );
    } else if !human {
        print_post_summary(post);
        for (path, bytes, was_skipped) in &paths {
            let verb = if *was_skipped { "exists" } else { "saved" };
            println!("{verb}: {} ({} bytes)", path.display(), bytes);
        }
    }
    Ok(())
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
    }
}
