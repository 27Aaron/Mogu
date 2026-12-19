//! CLI entry point.

mod args;
mod commands;
mod config;
mod output;
mod select;
mod sources;
mod ui;

use std::process::ExitCode;

use clap::FromArgMatches;

use self::args::{AuthCmd, BilibiliCmd, Cli, Commands, SetCmd, WeixinCmd};
use self::commands::{DownloadCmdOptions, ResolveCmdOptions};

fn main() -> ExitCode {
    reset_sigpipe_to_default();
    let early_lang = args::extract_cli_lang_arg(std::env::args_os());
    // Apply an early locale before loading `.env` so startup errors are localized.
    if let Some(raw) = early_lang.as_deref()
        && let Some(locale) = mogu::Locale::parse(raw)
    {
        mogu::set_locale(locale);
    } else {
        mogu::init_locale_from_env();
    }
    if let Err(error) = config::load_dotenv() {
        ui::err(mogu::t("cli.action.error"), error.to_string());
        return ExitCode::FAILURE;
    }
    match config::resolve_initial_locale(early_lang.as_deref()) {
        Ok(locale) => mogu::set_locale(locale),
        Err(error) => {
            ui::err(mogu::t("cli.action.error"), error.to_string());
            return ExitCode::FAILURE;
        }
    }
    let matches = args::localized_command().get_matches();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(error) => error.exit(),
    };
    init_tracing(cli.verbose);

    if cli.command.is_some() && cli.input.is_some() {
        ui::err(
            mogu::t("cli.action.error"),
            mogu::t("cli.main.conflicting_input"),
        );
        return ExitCode::FAILURE;
    }

    let command = match cli.command {
        Some(command) => command,
        None => match cli.input {
            Some(input) => Commands::Resolve {
                input,
                proxy: cli.proxy,
                cookie: cli.cookie,
                json: cli.json,
                pretty: cli.pretty,
                compact: cli.compact,
            },
            None => {
                let _ = args::localized_command().print_help();
                println!();
                return ExitCode::SUCCESS;
            }
        },
    };

    // Run synchronous subcommands directly without spawning a Tokio thread pool.
    if let Some(sync_result) = try_run_sync(&command) {
        return match sync_result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                ui::err(mogu::t("cli.action.error"), error.to_string());
                ExitCode::FAILURE
            }
        };
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(error) => {
            ui::err(
                mogu::t("cli.action.error"),
                mogu::tf(
                    "cli.main.runtime_init_failed",
                    &[("error", &error.to_string())],
                ),
            );
            return ExitCode::FAILURE;
        }
    };

    let outcome = runtime.block_on(async move {
        let run = run_async_command(command);
        tokio::select! {
            result = run => RunOutcome::Finished(result),
            _ = shutdown_signal() => {
                select::request_cancel();
                RunOutcome::Interrupted
            }
        }
    });
    // Give any cancelled blocking picker task a brief moment to restore terminal state.
    runtime.shutdown_timeout(std::time::Duration::from_millis(200));

    match outcome {
        RunOutcome::Finished(Ok(())) => ExitCode::SUCCESS,
        RunOutcome::Finished(Err(error)) => {
            ui::err(mogu::t("cli.action.error"), error.to_string());
            ExitCode::FAILURE
        }
        RunOutcome::Interrupted => {
            ui::err(
                mogu::t("cli.action.interrupted"),
                mogu::t("cli.interrupted"),
            );
            ExitCode::from(130)
        }
    }
}

enum RunOutcome {
    Finished(mogu::Result<()>),
    Interrupted,
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut stream) = sigterm {
                    let _ = stream.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn try_run_sync(command: &Commands) -> Option<mogu::Result<()>> {
    match command {
        Commands::CleanUrl { input, json } => Some(commands::clean_url(input, *json)),
        Commands::Platforms { check } => Some(commands::platforms(*check)),
        Commands::Auth { command } => match command {
            AuthCmd::Set { platform } => Some(commands::auth_set(platform)),
            AuthCmd::Logout { platform } => Some(commands::auth_logout(platform)),
            AuthCmd::Status { platform } => Some(commands::auth_status(platform.as_deref())),
            AuthCmd::Login { .. } => None,
        },
        Commands::Set { command } => match command {
            SetCmd::Lang { locale, clear } => Some(commands::set_lang(locale.as_deref(), *clear)),
            SetCmd::Proxy {
                platform,
                proxy,
                target,
                clear,
            } => Some(commands::set_proxy(
                platform,
                proxy.as_deref(),
                (*target).into(),
                *clear,
            )),
            SetCmd::List {
                json,
                pretty,
                compact,
            } => Some(commands::set_list(*json || *pretty || *compact, !*compact)),
            SetCmd::Show {
                platform,
                json,
                pretty,
                compact,
            } => Some(commands::set_show(
                platform,
                *json || *pretty || *compact,
                !*compact,
            )),
        },
        Commands::Completions { shell } => Some(commands::completions(*shell)),
        Commands::Bilibili { command } => match command {
            BilibiliCmd::Logout => Some(commands::bilibili_logout()),
            BilibiliCmd::Status => Some(commands::bilibili_status()),
            BilibiliCmd::Login => None,
        },
        Commands::Weixin { command } => match command {
            WeixinCmd::Logout => Some(commands::weixin_logout()),
            WeixinCmd::Status => Some(commands::weixin_status()),
            WeixinCmd::Login => None,
        },
        Commands::Resolve { .. } | Commands::Download { .. } | Commands::Doctor => None,
    }
}

async fn run_async_command(command: Commands) -> mogu::Result<()> {
    match command {
        Commands::Resolve {
            input,
            proxy,
            cookie,
            json,
            pretty,
            compact,
        } => {
            let emit_json = json || pretty || compact;
            commands::resolve(
                &input,
                ResolveCmdOptions {
                    proxy,
                    cookie,
                    json: emit_json,
                    pretty: !compact,
                },
            )
            .await
        }
        Commands::Download {
            input,
            output,
            prefer,
            source,
            first_only,
            force,
            save_metadata,
            proxy,
            parse_proxy,
            cookie,
            connections,
            concurrency,
            quiet,
            no_progress,
            json,
            pretty,
            compact,
        } => {
            let emit_json = json || pretty || compact;
            commands::download(
                &input,
                DownloadCmdOptions {
                    output,
                    prefer,
                    source,
                    first_only,
                    force,
                    save_metadata,
                    proxy,
                    parse_proxy,
                    cookie,
                    connections,
                    concurrency,
                    quiet,
                    no_progress,
                    json: emit_json,
                    pretty: !compact,
                },
            )
            .await
        }
        Commands::Doctor => commands::doctor().await,
        Commands::Auth {
            command:
                AuthCmd::Login {
                    platform,
                    bridge,
                    bind,
                },
        } => commands::auth_login(&platform, bridge, bind.as_deref()).await,
        Commands::Bilibili {
            command: BilibiliCmd::Login,
        } => commands::bilibili_login().await,
        Commands::Weixin {
            command: WeixinCmd::Login,
        } => commands::weixin_login().await,
        other => try_run_sync(&other).unwrap_or(Ok(())),
    }
}

/// Lets the process end quietly when a pipe reader such as `head` goes away.
///
/// Rust starts with `SIGPIPE` ignored, so a write to a closed pipe returns
/// `EPIPE` and the `println!` helpers panic with a backtrace instead of
/// exiting like every other Unix tool in a pipeline.
#[cfg(unix)]
fn reset_sigpipe_to_default() {
    // SAFETY: `signal` only changes this process's own disposition for SIGPIPE
    // and dereferences nothing.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

#[cfg(not(unix))]
fn reset_sigpipe_to_default() {}

fn init_tracing(verbose: bool) {
    if !verbose && std::env::var_os("RUST_LOG").is_none() {
        return;
    }
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| {
        if verbose {
            "info,mogu=debug".into()
        } else {
            "info".into()
        }
    });
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}
