//! CLI entry point.

mod args;
mod commands;
mod config;
mod ui;

use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches};

use self::args::{Cli, Commands};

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
    let matches = Cli::command().get_matches();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(error) => error.exit(),
    };
    init_tracing(cli.verbose);

    let command = match cli.command {
        Some(command) => command,
        None => {
            let _ = Cli::command().print_help();
            println!();
            return ExitCode::SUCCESS;
        }
    };

    let result = run(command);
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            ui::err(mogu::t("cli.action.error"), error.to_string());
            ExitCode::FAILURE
        }
    }
}

fn run(command: Commands) -> mogu::Result<()> {
    match command {
        Commands::Set {
            command: args::SetCmd::Lang { locale, clear },
        } => commands::set_lang(locale.as_deref(), clear),
        Commands::Completions { shell } => commands::completions(shell),
        Commands::Doctor => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| {
                    mogu::Error::Config(mogu::tf(
                        "cli.main.runtime_init_failed",
                        &[("error", &error.to_string())],
                    ))
                })?;
            runtime.block_on(commands::doctor())
        }
    }
}

/// Lets the process end quietly when a pipe reader such as `head` goes away.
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
