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

use self::args::{BilibiliCmd, Cli, Commands, WeixinCmd};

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
            eprintln!("error: failed to start runtime: {error}");
            return ExitCode::FAILURE;
        }
    };

    let result = runtime.block_on(async move {
        match cli.command {
            Commands::Resolve { input, json } => commands::resolve(&input, json).await,
            Commands::Download {
                input,
                output,
                prefer,
                source,
                first_only,
                force,
                json,
            } => commands::download(&input, output, prefer, source, first_only, force, json).await,
            Commands::Platforms { check } => commands::platforms(check),
            Commands::Doctor => commands::doctor(),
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
