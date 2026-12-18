//! CLI entry point.

mod args;
mod commands;
mod config;
mod output;
mod select;
mod sources;
mod ui;

use std::process::ExitCode;

use clap::Parser;

use self::args::{AuthCmd, BilibiliCmd, Cli, Commands, SetCmd, WeixinCmd};
use self::commands::{DownloadCmdOptions, ResolveCmdOptions};

fn main() -> ExitCode {
    reset_sigpipe_to_default();
    let cli = Cli::parse();
    if let Err(error) = config::load_dotenv() {
        ui::err("Error", error.to_string());
        return ExitCode::FAILURE;
    }
    init_tracing(cli.verbose);

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(error) => {
            ui::err("Error", format!("無法啟動非同步執行環境：{error}"));
            return ExitCode::FAILURE;
        }
    };

    let result = runtime.block_on(async move {
        if cli.command.is_some() && cli.input.is_some() {
            return Err(mogu::Error::Config(
                "不能同時傳入快捷解析連結與子命令；請只使用子命令或直接傳入連結".into(),
            ));
        }
        let command = match cli.command {
            Some(command) => command,
            None => Commands::Resolve {
                input: cli.input.unwrap_or_default(),
                proxy: cli.proxy,
                cookie: cli.cookie,
                json: cli.json,
                pretty: cli.pretty,
                compact: cli.compact,
            },
        };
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
            Commands::CleanUrl { input, json } => commands::clean_url(&input, json),
            Commands::Platforms { check } => commands::platforms(check),
            Commands::Doctor => commands::doctor(),
            Commands::Auth { command } => match command {
                AuthCmd::Login {
                    platform,
                    bridge,
                    bind,
                } => commands::auth_login(&platform, bridge, bind.as_deref()).await,
                AuthCmd::Set { platform } => commands::auth_set(&platform),
                AuthCmd::Logout { platform } => commands::auth_logout(&platform),
                AuthCmd::Status { platform } => commands::auth_status(platform.as_deref()),
            },
            Commands::Set { command } => match command {
                SetCmd::Proxy {
                    platform,
                    proxy,
                    target,
                    clear,
                } => commands::set_proxy(&platform, proxy.as_deref(), target.into(), clear),
                SetCmd::List {
                    json,
                    pretty,
                    compact,
                } => commands::set_list(json || pretty || compact, !compact),
                SetCmd::Show {
                    platform,
                    json,
                    pretty,
                    compact,
                } => commands::set_show(&platform, json || pretty || compact, !compact),
            },
            Commands::Completions { shell } => commands::completions(shell),
            Commands::Bilibili { command } => match command {
                BilibiliCmd::Login => commands::bilibili_login().await,
                BilibiliCmd::Logout => commands::bilibili_logout(),
                BilibiliCmd::Status => commands::bilibili_status(),
            },
            Commands::Weixin { command } => match command {
                WeixinCmd::Login => commands::weixin_login().await,
                WeixinCmd::Logout => commands::weixin_logout(),
                WeixinCmd::Status => commands::weixin_status(),
            },
        }
    });

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            ui::err("Error", error.to_string());
            ExitCode::FAILURE
        }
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
