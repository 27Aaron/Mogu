//! Command-line interface definitions.

use std::{ffi::OsString, fmt};

use clap::{Parser, Subcommand};
use clap_complete::Shell;

#[derive(Parser)]
#[command(name = "mogu", version, about = "Mogu media toolkit")]
pub struct Cli {
    /// Enable tracing; uses RUST_LOG when set.
    #[arg(long, short = 'v', global = true)]
    pub verbose: bool,

    /// Display language (`en`, `zh-CN`).
    #[arg(long, global = true, value_name = "LOCALE")]
    pub lang: Option<String>,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Manage saved settings.
    Set {
        #[command(subcommand)]
        command: SetCmd,
    },
    /// Generate shell completion scripts.
    Completions {
        /// Target shell (`bash`, `elvish`, `fish`, `powershell`, `zsh`).
        shell: Shell,
    },
    /// Check external tools.
    Doctor,
}

#[derive(Subcommand)]
pub enum SetCmd {
    /// Show, set, or clear the saved display language (`en`, `zh-CN`).
    Lang {
        /// Locale code (`en`, `zh-CN`). Shows current language when omitted.
        #[arg(value_name = "LOCALE")]
        locale: Option<String>,
        /// Clear the saved display language from config.
        #[arg(long)]
        clear: bool,
    },
}

impl fmt::Debug for Commands {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Set { .. } => "Set",
            Self::Completions { .. } => "Completions",
            Self::Doctor => "Doctor",
        };
        formatter.debug_struct(name).finish_non_exhaustive()
    }
}

impl fmt::Debug for SetCmd {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lang { locale, clear } => formatter
                .debug_struct("Lang")
                .field("locale", locale)
                .field("clear", clear)
                .finish(),
        }
    }
}

/// Pre-scans `args` for `--lang <LOCALE>` or `--lang=<LOCALE>` before full
/// clap parsing so `.env` / SQLite locale resolution runs prior to `--help`.
pub fn extract_cli_lang_arg<I>(args: I) -> Option<String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        let Some(text) = arg.to_str() else {
            continue;
        };
        if text == "--" {
            break;
        }
        if let Some(value) = text.strip_prefix("--lang=") {
            return Some(value.to_owned());
        }
        if text == "--lang" {
            return iter.next().and_then(|v| v.into_string().ok());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_set_lang_and_global_options() {
        let cli = Cli::try_parse_from(["mogu", "--lang", "en", "set", "lang", "zh-CN"]).unwrap();
        assert_eq!(cli.lang.as_deref(), Some("en"));
        assert!(matches!(
            cli.command,
            Some(Commands::Set {
                command: SetCmd::Lang {
                    locale: Some(ref code),
                    clear: false,
                }
            }) if code == "zh-CN"
        ));

        let cli = Cli::try_parse_from(["mogu", "set", "lang", "--clear"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Commands::Set {
                command: SetCmd::Lang {
                    locale: None,
                    clear: true,
                }
            })
        ));
    }

    #[test]
    fn extract_cli_lang_arg_handles_both_forms_and_stops_at_double_dash() {
        use std::ffi::OsString;
        let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            super::extract_cli_lang_arg(args(&["mogu", "--lang", "zh-CN", "--help"])),
            Some("zh-CN".to_owned())
        );
        assert_eq!(
            super::extract_cli_lang_arg(args(&["mogu", "--lang=en", "doctor"])),
            Some("en".to_owned())
        );
        assert_eq!(
            super::extract_cli_lang_arg(args(&["mogu", "--", "--lang", "zh-CN"])),
            None
        );
    }
}
