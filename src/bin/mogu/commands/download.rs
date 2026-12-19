//! Resolve and download subcommands.

use std::io;
use std::path::{Path, PathBuf};

use mogu::{
    ContentKind, MediaSource, MediaSourceKind, PlatformId, ResolvedPost, Result,
    media::{DownloadedMedia, MediaDownloader, YtDlpConfig, ytdlp},
};
use url::Url;

use crate::{
    args::Prefer,
    config::{self, build_kit_for_platform, resolve_download_proxy},
    output::{
        post_json_value, print_json_value, print_post_json, print_post_summary, stream_post_header,
        stream_post_summary,
    },
    select,
    sources::{self, download_plan, is_independent_set, requested_source_index, select_sources},
    ui::{self, Spinner},
};

pub struct ResolveCmdOptions {
    pub proxy: Option<String>,
    pub cookie: Option<String>,
    pub json: bool,
    pub pretty: bool,
}

pub struct DownloadCmdOptions {
    pub output: Option<PathBuf>,
    pub prefer: Prefer,
    pub source: Option<usize>,
    pub first_only: bool,
    pub force: bool,
    pub save_metadata: bool,
    pub proxy: Option<String>,
    pub parse_proxy: Option<String>,
    pub cookie: Option<String>,
    pub connections: usize,
    pub concurrency: usize,
    pub quiet: bool,
    pub no_progress: bool,
    pub json: bool,
    pub pretty: bool,
}

fn build_kit_for_input(
    input: &str,
    parse_proxy_override: Option<&str>,
    cookie_override: Option<&str>,
) -> Result<mogu::Mogu> {
    let (platform, _) = config::match_platform_static(input)?;
    build_kit_for_platform(platform, parse_proxy_override, cookie_override)
}

pub async fn resolve(input: &str, opts: ResolveCmdOptions) -> Result<()> {
    if let Some(raw_proxy) = opts.proxy.as_deref() {
        let _ = mogu::validate_proxy_url(raw_proxy)?;
    }
    let kit = build_kit_for_input(input, opts.proxy.as_deref(), opts.cookie.as_deref())?;
    let spinner = if ui::interactive(opts.json) {
        Some(Spinner::start(mogu::t("cli.resolve.resolving")))
    } else {
        None
    };

    let post = match kit.resolve_text(input).await {
        Ok(post) => post,
        Err(error) => {
            if let Some(spinner) = spinner {
                spinner
                    .finish_err(mogu::t("cli.action.failed"), mogu::t("cli.resolve.failed"))
                    .await;
            }
            return Err(error);
        }
    };

    if let Some(spinner) = spinner {
        spinner.finish_silent().await;
    }

    if opts.json {
        print_post_json(&post, opts.pretty)?;
    } else if ui::interactive(opts.json) {
        stream_post_summary(&post).await;
    } else {
        print_post_summary(&post);
    }
    Ok(())
}

pub async fn download(input: &str, opts: DownloadCmdOptions) -> Result<()> {
    if opts.connections == 0 || opts.concurrency == 0 {
        return Err(mogu::Error::Config(
            mogu::t("cli.download.invalid_concurrency").into(),
        ));
    }
    if let Some(raw_proxy) = opts.parse_proxy.as_deref() {
        let _ = mogu::validate_proxy_url(raw_proxy)?;
    }
    let kit = build_kit_for_input(input, opts.parse_proxy.as_deref(), opts.cookie.as_deref())?;
    let human = !opts.quiet && ui::interactive(opts.json);
    let show_progress = human && !opts.no_progress;

    let resolve_spin = if show_progress {
        Some(Spinner::start(mogu::t("cli.resolve.resolving")))
    } else {
        None
    };
    let post = match kit.resolve_text(input).await {
        Ok(post) => post,
        Err(error) => {
            if let Some(spinner) = resolve_spin {
                spinner
                    .finish_err(mogu::t("cli.action.failed"), mogu::t("cli.resolve.failed"))
                    .await;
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

    let dir = opts.output.unwrap_or_else(config::default_output_dir);

    if post.media.is_empty() && matches!(post.kind, ContentKind::Text | ContentKind::RichText) {
        return finish_with_sidecar(
            human,
            opts.json,
            opts.pretty,
            opts.quiet,
            opts.save_metadata,
            &post,
            &dir,
            &[],
            &[],
        );
    }

    let download_proxy = resolve_download_proxy(post.platform, opts.proxy.as_deref())?;
    let mut downloader = kit
        .media_downloader_for_with_proxy(&post, &dir, download_proxy.clone())?
        .with_concurrency(opts.concurrency)
        .with_connections(opts.connections);
    if opts.force {
        downloader = downloader.with_skip_existing(false);
    }

    let all_sources: Vec<&MediaSource> = post.media_sources().collect();
    let multi_media = is_independent_set(post.kind) && opts.source.is_none() && !opts.first_only;

    // Prompt only when the source is not pinned and raw input is available.
    let chosen: Vec<(usize, &MediaSource)> = if human
        && select::is_interactive()
        && opts.source.is_none()
        && !opts.first_only
        && all_sources.len() > 1
    {
        let table = select::source_option_table(&all_sources);
        let default = match opts.prefer {
            Prefer::Best => 0,
            Prefer::Smallest => all_sources.len().saturating_sub(1),
        };
        let picked = tokio::task::spawn_blocking(move || {
            let header = Some(table.header.as_str());
            if multi_media {
                select::pick_many(&table.rows, true, header)
            } else {
                select::pick_one(&table.rows, default, header).map(|opt| opt.map(|idx| vec![idx]))
            }
        })
        .await
        .map_err(|err| mogu::Error::Terminal(err.to_string()))??;
        let Some(picked) = picked else {
            return Err(mogu::Error::Terminal(
                mogu::t("cli.download.cancelled").into(),
            ));
        };
        let count = picked.len().to_string();
        let indices = picked
            .iter()
            .map(|i| format!("[{}]", i + 1))
            .collect::<Vec<_>>()
            .join(" ");
        ui::ok(
            mogu::t("cli.action.selected"),
            mogu::tf(
                "cli.download.selected_summary",
                &[("count", &count), ("indices", &indices)],
            ),
        );
        picked
            .into_iter()
            .map(|index| (index, all_sources[index]))
            .collect()
    } else if multi_media {
        all_sources.into_iter().enumerate().collect()
    } else {
        let selected_index = requested_source_index(post.kind, opts.source, opts.first_only);
        select_sources(&post, opts.prefer, selected_index)?
    };

    if chosen.is_empty() {
        return Err(mogu::Error::MediaUnavailable);
    }

    let units = download_plan(&post, &chosen)?;
    let external_cookie = if let Some(raw) = opts.cookie.as_deref() {
        Some(
            mogu::CookieCredential::parse_flexible(raw)?
                .as_str()
                .to_owned(),
        )
    } else {
        config::load_platform_cookie(post.platform)?
    };
    download_units(
        human,
        show_progress,
        opts.quiet,
        opts.force,
        opts.save_metadata,
        &post,
        &downloader,
        download_proxy.as_ref(),
        external_cookie.as_deref(),
        &units,
        opts.json,
        opts.pretty,
        &dir,
    )
    .await
}

/// Writes the Markdown sidecar (and optional metadata JSON), then reports the saved files.
///
/// The media are already on disk when the sidecar is attempted, so a sidecar
/// failure still reports them before surfacing the error: a script must be
/// able to find what was saved even when the run exits non-zero.
#[allow(clippy::too_many_arguments)]
fn finish_with_sidecar(
    human: bool,
    json: bool,
    pretty: bool,
    quiet: bool,
    save_metadata: bool,
    post: &ResolvedPost,
    directory: &Path,
    local_images: &[(&Url, String)],
    files: &[(&Path, u64, bool)],
) -> Result<()> {
    let text_path = match write_article_markdown(post, directory, local_images) {
        Ok(text_path) => text_path,
        Err(error) => {
            let _ = report_results(human, json, pretty, quiet, post, files, &None, &None);
            return Err(error);
        }
    };
    let metadata_path = if save_metadata {
        match write_metadata_json(post, directory, files, text_path.as_deref()) {
            Ok(path) => Some(path),
            Err(error) => {
                let _ = report_results(human, json, pretty, quiet, post, files, &text_path, &None);
                return Err(error);
            }
        }
    } else {
        None
    };
    report_results(
        human,
        json,
        pretty,
        quiet,
        post,
        files,
        &text_path,
        &metadata_path,
    )
}

#[allow(clippy::too_many_arguments)]
fn report_results(
    human: bool,
    json: bool,
    pretty: bool,
    quiet: bool,
    post: &ResolvedPost,
    files: &[(&Path, u64, bool)],
    text_path: &Option<PathBuf>,
    metadata_path: &Option<PathBuf>,
) -> Result<()> {
    if json {
        let files: Vec<(PathBuf, u64, bool)> = files
            .iter()
            .map(|(path, bytes, skipped)| ((*path).to_path_buf(), *bytes, *skipped))
            .collect();
        print_download_json(post, &files, text_path, metadata_path, pretty)
    } else if quiet {
        Ok(())
    } else if !human {
        print_saved_files(files, text_path, metadata_path);
        Ok(())
    } else {
        if let Some(text_path) = text_path {
            ui::ok(mogu::t("cli.label.text"), text_path.display().to_string());
        }
        if let Some(metadata_path) = metadata_path {
            ui::ok(
                mogu::t("cli.label.metadata"),
                metadata_path.display().to_string(),
            );
        }
        Ok(())
    }
}

/// Prints the machine-friendly result: one `saved`/`exists` line per file.
///
/// The post summary is deliberately left out. Its source rows carry signed
/// media URLs, which must not end up in redirected output and captured logs;
/// `mogu resolve` is the command that reports them.
fn print_saved_files(
    files: &[(&Path, u64, bool)],
    text_path: &Option<PathBuf>,
    metadata_path: &Option<PathBuf>,
) {
    let mut stdout = io::stdout().lock();
    let _ = write_saved_files(
        &mut stdout,
        files,
        text_path.as_deref(),
        metadata_path.as_deref(),
    );
}

fn write_saved_files(
    writer: &mut impl io::Write,
    files: &[(&Path, u64, bool)],
    text_path: Option<&Path>,
    metadata_path: Option<&Path>,
) -> io::Result<()> {
    for (path, bytes, skipped) in files {
        let verb = if *skipped { "exists" } else { "saved" };
        writeln!(writer, "{verb}: {} ({} bytes)", path.display(), bytes)?;
    }
    if let Some(text_path) = text_path {
        writeln!(writer, "text: {}", text_path.display())?;
    }
    if let Some(metadata_path) = metadata_path {
        writeln!(writer, "metadata: {}", metadata_path.display())?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn download_units(
    human: bool,
    show_progress: bool,
    quiet: bool,
    force: bool,
    save_metadata: bool,
    post: &ResolvedPost,
    downloader: &MediaDownloader,
    download_proxy: Option<&Url>,
    external_cookie: Option<&str>,
    units: &[(u32, sources::DownloadSources<'_>)],
    json: bool,
    pretty: bool,
    directory: &Path,
) -> Result<()> {
    let total_files = units.len();
    let total_files_str = total_files.to_string();
    let download_spin = if show_progress {
        let initial = if total_files == 1 {
            mogu::t("cli.download.progress_single").to_owned()
        } else {
            mogu::tf(
                "cli.download.progress_multi_ellipsis",
                &[("current", "1"), ("total", &total_files_str)],
            )
        };
        Some(Spinner::start(initial))
    } else {
        None
    };

    enum SavedUnit {
        Direct(DownloadedMedia),
        External {
            path: PathBuf,
            bytes: u64,
            existed_before: bool,
        },
    }

    impl SavedUnit {
        async fn cleanup(self) {
            match self {
                Self::Direct(media) => {
                    if let Err(error) = media.cleanup().await {
                        tracing::warn!(
                            path = %media.path.display(),
                            %error,
                            "failed to clean up a partial multi-file download"
                        );
                    }
                }
                Self::External {
                    path,
                    existed_before,
                    ..
                } => {
                    if !existed_before {
                        let _ = tokio::fs::remove_file(&path).await;
                    }
                }
            }
        }

        fn into_saved_tuple(self) -> (PathBuf, u64, bool) {
            match self {
                Self::Direct(media) => {
                    let bytes = media.bytes;
                    let was_skipped = media.skipped;
                    (media.keep(), bytes, was_skipped)
                }
                Self::External {
                    path,
                    bytes,
                    existed_before,
                } => (path, bytes, existed_before),
            }
        }
    }

    let ordered_units: Vec<SavedUnit> = if downloader.concurrency() > 1 && total_files > 1 {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let permits = Arc::new(tokio::sync::Semaphore::new(downloader.concurrency()));
        let completed = Arc::new(AtomicUsize::new(0));
        let mut join_set = tokio::task::JoinSet::new();

        for (file_index, (sequence, sources)) in units.iter().enumerate() {
            let permit_pool = Arc::clone(&permits);
            let completed = Arc::clone(&completed);
            let label = download_spin.as_ref().map(Spinner::label);
            let downloader = downloader.clone();
            let sequence = *sequence;
            let owned_sources: Vec<MediaSource> = sources.iter().map(|s| (*s).clone()).collect();
            let platform = post.platform;
            let stem_base = post.download_file_stem();
            let directory = directory.to_path_buf();
            let download_proxy = download_proxy.cloned();
            let external_cookie = external_cookie.map(str::to_owned);

            join_set.spawn(async move {
                let _permit = permit_pool.acquire_owned().await.map_err(|_| {
                    mogu::Error::Download(mogu::t("media.dl.concurrency_closed").into())
                })?;
                let saved = if let Some(external_src) = owned_sources
                    .first()
                    .filter(|src| src.provenance == MediaSourceKind::External)
                {
                    let stem = format!("{stem_base}_{sequence}");
                    let pre_existing = !force && stem_exists_in_dir(&directory, &stem).await;
                    let ytdlp_cfg = build_ytdlp_config(
                        platform,
                        &external_src.url,
                        download_proxy,
                        external_cookie.as_deref(),
                        force,
                    );
                    let result = ytdlp::download_media(
                        &external_src.url,
                        &directory,
                        &stem,
                        &ytdlp_cfg,
                        |_| {},
                    )
                    .await?;
                    SavedUnit::External {
                        path: result.path,
                        bytes: result.bytes,
                        existed_before: pre_existing,
                    }
                } else {
                    let media = downloader
                        .download_playable_indexed_with_progress(
                            owned_sources.iter(),
                            sequence,
                            |_| {},
                        )
                        .await?;
                    SavedUnit::Direct(media)
                };
                let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(label) = &label {
                    let done_str = done.to_string();
                    let total_str = total_files.to_string();
                    label.set(mogu::tf(
                        "cli.download.progress_multi_ellipsis",
                        &[("current", &done_str), ("total", &total_str)],
                    ));
                }
                Ok::<(usize, SavedUnit), mogu::Error>((file_index, saved))
            });
        }

        let mut ordered: Vec<Option<SavedUnit>> = (0..total_files).map(|_| None).collect();
        let mut first_error: Option<mogu::Error> = None;
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(Ok((idx, saved))) => {
                    if first_error.is_some() {
                        saved.cleanup().await;
                    } else {
                        ordered[idx] = Some(saved);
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
                        first_error = Some(mogu::Error::Download(mogu::tf(
                            "media.dl.concurrency_task_aborted",
                            &[("error", &join_err.to_string())],
                        )));
                        join_set.abort_all();
                    }
                }
            }
        }
        if let Some(error) = first_error {
            if let Some(spinner) = download_spin {
                spinner
                    .finish_err(mogu::t("cli.action.failed"), mogu::t("cli.download.failed"))
                    .await;
            }
            for item in ordered.into_iter().flatten() {
                item.cleanup().await;
            }
            return Err(error);
        }
        ordered.into_iter().flatten().collect()
    } else {
        let mut saved_items: Vec<SavedUnit> = Vec::with_capacity(total_files);
        for (file_index, (sequence, sources)) in units.iter().enumerate() {
            let file_no = file_index + 1;
            let file_no_str = file_no.to_string();
            let label_prefix = if total_files == 1 {
                mogu::t("cli.download.progress_single").to_owned()
            } else {
                mogu::tf(
                    "cli.download.progress_multi",
                    &[("current", &file_no_str), ("total", &total_files_str)],
                )
            };
            let label = download_spin.as_ref().map(|spinner| {
                let label = spinner.label();
                if total_files > 1 {
                    label.set(mogu::tf(
                        "cli.download.progress_multi_ellipsis",
                        &[("current", &file_no_str), ("total", &total_files_str)],
                    ));
                }
                label
            });

            if let Some(external_src) = sources
                .first()
                .copied()
                .filter(|src| src.provenance == MediaSourceKind::External)
            {
                let stem = if total_files == 1 {
                    post.download_file_stem()
                } else {
                    format!("{}_{sequence}", post.download_file_stem())
                };
                let pre_existing = !force && stem_exists_in_dir(directory, &stem).await;
                let ytdlp_cfg = build_ytdlp_config(
                    post.platform,
                    &external_src.url,
                    download_proxy.cloned(),
                    external_cookie,
                    force,
                );
                let result = ytdlp::download_media(
                    &external_src.url,
                    directory,
                    &stem,
                    &ytdlp_cfg,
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
                match result {
                    Ok(saved) => {
                        saved_items.push(SavedUnit::External {
                            path: saved.path,
                            bytes: saved.bytes,
                            existed_before: pre_existing,
                        });
                    }
                    Err(error) => {
                        if let Some(spinner) = download_spin {
                            spinner
                                .finish_err(
                                    mogu::t("cli.action.failed"),
                                    mogu::t("cli.download.failed"),
                                )
                                .await;
                        }
                        for item in saved_items {
                            item.cleanup().await;
                        }
                        return Err(error);
                    }
                }
                continue;
            }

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
                        spinner
                            .finish_err(
                                mogu::t("cli.action.failed"),
                                mogu::t("cli.download.failed"),
                            )
                            .await;
                    }
                    for item in saved_items {
                        item.cleanup().await;
                    }
                    return Err(error);
                }
            };
            saved_items.push(SavedUnit::Direct(media));
        }
        saved_items
    };

    let paths: Vec<(PathBuf, u64, bool)> = ordered_units
        .into_iter()
        .map(SavedUnit::into_saved_tuple)
        .collect();

    if human {
        let (action, detail) = if let [(path, bytes, skipped)] = paths.as_slice() {
            let action = if *skipped {
                mogu::t("cli.action.exists")
            } else {
                mogu::t("cli.action.saved")
            };
            (
                action,
                format!("{}  ·  {}", path.display(), ui::format_bytes(*bytes)),
            )
        } else {
            let skipped = paths.iter().filter(|(_, _, skipped)| *skipped).count();
            let total = paths
                .iter()
                .fold(0_u64, |total, (_, bytes, _)| total.saturating_add(*bytes));
            let count_str = paths.len().to_string();
            let size_str = ui::format_bytes(total);
            if skipped == paths.len() {
                (
                    mogu::t("cli.action.exists"),
                    mogu::tf(
                        "cli.download.summary_files",
                        &[("count", &count_str), ("size", &size_str)],
                    ),
                )
            } else if skipped > 0 {
                let skipped_str = skipped.to_string();
                (
                    mogu::t("cli.action.saved"),
                    mogu::tf(
                        "cli.download.summary_files_skipped",
                        &[
                            ("count", &count_str),
                            ("skipped", &skipped_str),
                            ("size", &size_str),
                        ],
                    ),
                )
            } else {
                (
                    mogu::t("cli.action.saved"),
                    mogu::tf(
                        "cli.download.summary_files",
                        &[("count", &count_str), ("size", &size_str)],
                    ),
                )
            }
        };
        if let Some(spinner) = download_spin {
            spinner.finish_ok(action, detail).await;
        } else {
            ui::ok(action, detail);
        }
    } else if let Some(spinner) = download_spin {
        spinner.finish_silent().await;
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
    finish_with_sidecar(
        human,
        json,
        pretty,
        quiet,
        save_metadata,
        post,
        directory,
        &local_images,
        &files,
    )
}

/// Prints a stable download result with one entry per saved file.
fn print_download_json(
    post: &ResolvedPost,
    files: &[(PathBuf, u64, bool)],
    content_path: &Option<PathBuf>,
    metadata_path: &Option<PathBuf>,
    pretty: bool,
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
        "metadata_path": metadata_path,
        "files": files.iter().map(|(path, bytes, skipped)| serde_json::json!({
            "path": path,
            "bytes": bytes,
            "skipped": skipped,
        })).collect::<Vec<_>>(),
    });
    print_json_value(&value, pretty)
}

fn write_metadata_json(
    post: &ResolvedPost,
    directory: &Path,
    files: &[(&Path, u64, bool)],
    content_path: Option<&Path>,
) -> Result<PathBuf> {
    std::fs::create_dir_all(directory).map_err(|source| mogu::Error::Storage {
        path: directory.to_owned(),
        source,
    })?;
    let path = directory.join(format!("{}.metadata.json", post.download_file_stem()));
    let mut value = post_json_value(post);
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "content_path".into(),
            serde_json::json!(content_path.map(|p| p.display().to_string())),
        );
        obj.insert(
            "files".into(),
            serde_json::json!(
                files
                    .iter()
                    .map(|(file_path, bytes, skipped)| serde_json::json!({
                        "path": file_path.display().to_string(),
                        "bytes": bytes,
                        "skipped": skipped,
                    }))
                    .collect::<Vec<_>>()
            ),
        );
    }
    let encoded = serde_json::to_string_pretty(&value).map_err(mogu::Error::Serialization)?;
    write_private_file(&path, encoded.as_bytes())?;
    Ok(path)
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
            source: std::io::Error::other(mogu::t("cli.download.text_symlink_refused")),
        });
    }
    mogu::write_private_file(path, bytes).map_err(|source| mogu::Error::Storage {
        path: path.to_owned(),
        source,
    })
}

fn build_ytdlp_config(
    platform: PlatformId,
    url: &Url,
    download_proxy: Option<Url>,
    external_cookie: Option<&str>,
    force: bool,
) -> YtDlpConfig {
    let mut cfg = YtDlpConfig::new().with_proxy(download_proxy);
    if let Some(domain) = external_cookie_domain(platform, url) {
        cfg = cfg.with_cookie_header(external_cookie, domain);
    }
    let mut extra_args = Vec::new();
    if platform == PlatformId::Youtube {
        extra_args.extend(["-S", "+codec:h264,filesize~500M"]);
    }
    if force {
        extra_args.push("--force-overwrites");
    }
    if !extra_args.is_empty() {
        cfg = cfg.with_extra_args(extra_args);
    }
    cfg
}

async fn stem_exists_in_dir(directory: &Path, stem: &str) -> bool {
    if stem.is_empty() {
        return false;
    }
    let prefix = format!("{stem}.");
    let Ok(mut entries) = tokio::fs::read_dir(directory).await else {
        return false;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        if entry.file_type().await.is_ok_and(|ft| ft.is_file())
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix) && !name.ends_with(".part"))
        {
            return true;
        }
    }
    false
}

/// Returns the apex cookie domain only when `url` belongs to that platform's
/// credentialed origin, preventing cross-domain cookie leakage and subdomain mis-scoping.
fn external_cookie_domain(platform: PlatformId, url: &Url) -> Option<&'static str> {
    let host = url.host_str()?.to_ascii_lowercase();
    let matches_apex = |apex: &str| host == apex || host.ends_with(&format!(".{apex}"));
    match platform {
        PlatformId::Bilibili if matches_apex("bilibili.com") => Some("bilibili.com"),
        PlatformId::Facebook if matches_apex("facebook.com") => Some("facebook.com"),
        PlatformId::Instagram if matches_apex("instagram.com") => Some("instagram.com"),
        PlatformId::Snapchat if matches_apex("snapchat.com") => Some("snapchat.com"),
        PlatformId::Tiktok if matches_apex("tiktok.com") => Some("tiktok.com"),
        PlatformId::Youtube if matches_apex("youtube.com") || host == "youtu.be" => {
            Some("youtube.com")
        }
        _ => None,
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
        write_saved_files(
            &mut output,
            &files,
            Some(Path::new("/tmp/post.md")),
            Some(Path::new("/tmp/post.metadata.json")),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "saved: /tmp/a.jpg (100 bytes)\nexists: /tmp/b.jpg (200 bytes)\ntext: /tmp/post.md\nmetadata: /tmp/post.metadata.json\n"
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
            duration_secs: None,
            thumb_url: None,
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

    #[test]
    fn external_cookie_domain_scopes_to_apex_and_rejects_foreign_hosts() {
        assert_eq!(
            external_cookie_domain(
                PlatformId::Bilibili,
                &Url::parse("https://www.bilibili.com/video/BV1GJ411x7h7").unwrap(),
            ),
            Some("bilibili.com")
        );
        assert_eq!(
            external_cookie_domain(
                PlatformId::Bilibili,
                &Url::parse("https://www.bilibili.tv/en/video/12345").unwrap(),
            ),
            None
        );
        assert_eq!(
            external_cookie_domain(
                PlatformId::Youtube,
                &Url::parse("https://youtu.be/dQw4w9WgXcQ").unwrap(),
            ),
            Some("youtube.com")
        );
        assert_eq!(
            external_cookie_domain(
                PlatformId::Tiktok,
                &Url::parse("https://attacker.example/video/123").unwrap(),
            ),
            None
        );
    }
}
