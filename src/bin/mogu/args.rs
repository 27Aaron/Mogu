//! Command-line interface definitions.

use std::{fmt, path::PathBuf};

use clap::{Parser, Subcommand, ValueEnum};
use clap_complete::Shell;

use crate::config::ProxyTarget;

#[derive(Parser)]
#[command(
    name = "mogu",
    version,
    about = "Mogu CLI — resolve and download social media posts",
    subcommand_precedence_over_arg = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// Enable tracing; uses RUST_LOG when set.
    #[arg(long, short = 'v', global = true)]
    pub verbose: bool,

    /// Display language (`zh-TW`, `zh-CN`, `en`, `ru`, `ja`).
    #[arg(long, global = true, value_name = "LOCALE")]
    pub lang: Option<String>,

    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Shorthand for `mogu resolve <INPUT>`: share URL or pasted share text.
    #[arg(value_name = "INPUT")]
    pub input: Option<String>,

    /// Optional proxy URL for shorthand resolve.
    #[arg(long, requires = "input")]
    pub proxy: Option<String>,

    /// Optional Cookie override for shorthand resolve.
    #[arg(long, requires = "input")]
    pub cookie: Option<String>,

    /// Emit the complete shorthand resolve result as JSON.
    #[arg(long, requires = "input")]
    pub json: bool,

    /// Format shorthand JSON output with indentation (implies `--json`).
    #[arg(long, conflicts_with = "compact", requires = "input")]
    pub pretty: bool,

    /// Emit compact single-line shorthand JSON (implies `--json`).
    #[arg(long, conflicts_with = "pretty", requires = "input")]
    pub compact: bool,
}

impl fmt::Debug for Cli {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cli")
            .field("verbose", &self.verbose)
            .field("lang", &self.lang)
            .field("has_command", &self.command.is_some())
            .field("has_input", &self.input.is_some())
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .field("json", &self.json)
            .field("pretty", &self.pretty)
            .field("compact", &self.compact)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Prefer {
    /// Try the highest-quality source first.
    Best,
    /// Try the smallest source first.
    Smallest,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ProxyTargetArg {
    /// Apply only to metadata resolution requests.
    Parse,
    /// Apply only to media download requests.
    Download,
    /// Apply to both resolution and download requests.
    All,
}

impl From<ProxyTargetArg> for ProxyTarget {
    fn from(value: ProxyTargetArg) -> Self {
        match value {
            ProxyTargetArg::Parse => Self::Parse,
            ProxyTargetArg::Download => Self::Download,
            ProxyTargetArg::All => Self::All,
        }
    }
}

#[derive(Subcommand)]
pub enum Commands {
    /// Resolve a share URL or pasted share text.
    Resolve {
        /// Share URL or pasted share text.
        input: String,
        /// Optional proxy URL for this resolve invocation.
        #[arg(long)]
        proxy: Option<String>,
        /// Optional Cookie override for this resolve invocation.
        #[arg(long)]
        cookie: Option<String>,
        /// Emit the complete result as JSON.
        #[arg(long)]
        json: bool,
        /// Format JSON output with indentation (implies `--json`).
        #[arg(long, conflicts_with = "compact")]
        pretty: bool,
        /// Emit compact single-line JSON (implies `--json`).
        #[arg(long, conflicts_with = "pretty")]
        compact: bool,
    },
    /// Resolve and download a playable video, image set, or text post.
    Download {
        /// Share URL or pasted share text.
        input: String,
        /// Output directory; defaults to `MOGU_OUT` or `./downloads`.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Order for automatic source selection.
        #[arg(long, value_enum, default_value_t = Prefer::Best)]
        prefer: Prefer,
        /// Download one source by its zero-based `mogu resolve` index.
        #[arg(long)]
        source: Option<usize>,
        /// Download only the first image in an image set.
        #[arg(long)]
        first_only: bool,
        /// Re-download even when a complete local file already exists.
        #[arg(long)]
        force: bool,
        /// Save structured post metadata next to the downloaded files.
        #[arg(short = 'm', long = "save-metadata", alias = "metadata")]
        save_metadata: bool,
        /// Optional proxy URL for media downloads.
        #[arg(long, alias = "download-proxy")]
        proxy: Option<String>,
        /// Optional proxy URL for metadata resolution.
        #[arg(long)]
        parse_proxy: Option<String>,
        /// Optional Cookie override for metadata resolution.
        #[arg(long, alias = "parse-cookie")]
        cookie: Option<String>,
        /// Per-file segment connection limit (1 disables segmentation).
        #[arg(long, default_value_t = 4)]
        connections: usize,
        /// Maximum concurrent media file downloads.
        #[arg(long, default_value_t = 4)]
        concurrency: usize,
        /// Suppress status and progress output.
        #[arg(short = 'q', long)]
        quiet: bool,
        /// Disable interactive download progress output.
        #[arg(long)]
        no_progress: bool,
        /// Emit the result as JSON.
        #[arg(long)]
        json: bool,
        /// Format JSON output with indentation (implies `--json`).
        #[arg(long, conflicts_with = "compact")]
        pretty: bool,
        /// Emit compact single-line JSON (implies `--json`).
        #[arg(long, conflicts_with = "pretty")]
        compact: bool,
    },
    /// Extract and clean the canonical share URL from text or a tracking link.
    CleanUrl {
        /// Share URL or pasted share text.
        input: String,
        /// Emit the result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List the platform resolvers included in this build.
    Platforms {
        /// Include credential and capability status.
        #[arg(long)]
        check: bool,
    },
    /// Check local credentials, external tools, and registered platforms.
    Doctor,
    /// Unified login, cookie, and credential status commands for all platforms.
    Auth {
        #[command(subcommand)]
        command: AuthCmd,
    },
    /// Manage per-platform proxy settings and inspect saved configuration.
    Set {
        #[command(subcommand)]
        command: SetCmd,
    },
    /// Generate shell completion scripts.
    Completions {
        /// Target shell (`bash`, `zsh`, `fish`, `powershell`, `elvish`).
        shell: Shell,
    },
    /// Bilibili account helpers (legacy alias for `mogu auth ... bilibili`).
    Bilibili {
        #[command(subcommand)]
        command: BilibiliCmd,
    },
    /// Weixin Channels account helpers.
    ///
    /// `wechat` stays available as a hidden alias for older scripts.
    #[command(alias = "wechat")]
    Weixin {
        #[command(subcommand)]
        command: WeixinCmd,
    },
}

#[derive(Debug, Subcommand)]
pub enum AuthCmd {
    /// Interactive terminal QR login (native upstream QR or local one-time QR bridge).
    Login {
        /// Platform ID (e.g. `bilibili`, `weixin_channels`, `douyin`).
        platform: String,
        /// Force using the local one-time LAN QR bridge page.
        #[arg(long)]
        bridge: bool,
        /// Optional bind IP or `IP:PORT` for the local QR bridge listener.
        #[arg(long)]
        bind: Option<String>,
    },
    /// Save a platform Cookie using hidden terminal input (never recorded in shell history).
    Set {
        /// Platform ID.
        platform: String,
    },
    /// Remove the saved Cookie for a platform from the local SQLite database.
    Logout {
        /// Platform ID.
        platform: String,
    },
    /// Inspect credential status for one platform or all login-capable platforms.
    Status {
        /// Optional platform ID; lists all login-capable platforms when omitted.
        platform: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum SetCmd {
    /// Show, set, or clear the saved display language (`zh-TW`, `zh-CN`, `en`, `ru`, `ja`).
    Lang {
        /// Locale code (`zh-TW`, `zh-CN`, `en`, `ru`, `ja`). Shows current language when omitted.
        #[arg(value_name = "LOCALE")]
        locale: Option<String>,
        /// Clear the saved display language from config.
        #[arg(long)]
        clear: bool,
    },
    /// Set or clear the proxy for a platform.
    Proxy {
        /// Platform ID.
        platform: String,
        /// Proxy URL, e.g. `http://127.0.0.1:7890` or `socks5h://127.0.0.1:1080`.
        proxy: Option<String>,
        /// Which stage this proxy applies to.
        #[arg(long = "for", value_enum, default_value_t = ProxyTargetArg::All)]
        target: ProxyTargetArg,
        /// Clear the stored proxy for this target.
        #[arg(long)]
        clear: bool,
    },
    /// List proxy and cookie status for every platform.
    List {
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
        /// Format JSON output with indentation (implies `--json`).
        #[arg(long, conflicts_with = "compact")]
        pretty: bool,
        /// Emit compact single-line JSON (implies `--json`).
        #[arg(long, conflicts_with = "pretty")]
        compact: bool,
    },
    /// Show saved proxy and cookie status for one platform.
    Show {
        /// Platform ID.
        platform: String,
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
        /// Format JSON output with indentation (implies `--json`).
        #[arg(long, conflicts_with = "compact")]
        pretty: bool,
        /// Emit compact single-line JSON (implies `--json`).
        #[arg(long, conflicts_with = "pretty")]
        compact: bool,
    },
}

impl fmt::Debug for Commands {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Resolve { .. } => "Resolve",
            Self::Download { .. } => "Download",
            Self::CleanUrl { .. } => "CleanUrl",
            Self::Platforms { .. } => "Platforms",
            Self::Doctor => "Doctor",
            Self::Auth { .. } => "Auth",
            Self::Set { .. } => "Set",
            Self::Completions { .. } => "Completions",
            Self::Bilibili { .. } => "Bilibili",
            Self::Weixin { .. } => "Weixin",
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
            Self::Proxy {
                platform,
                proxy,
                target,
                clear,
            } => formatter
                .debug_struct("Proxy")
                .field("platform", platform)
                .field("has_proxy", &proxy.is_some())
                .field("target", target)
                .field("clear", clear)
                .finish(),
            Self::List {
                json,
                pretty,
                compact,
            } => formatter
                .debug_struct("List")
                .field("json", json)
                .field("pretty", pretty)
                .field("compact", compact)
                .finish(),
            Self::Show {
                platform,
                json,
                pretty,
                compact,
            } => formatter
                .debug_struct("Show")
                .field("platform", platform)
                .field("json", json)
                .field("pretty", pretty)
                .field("compact", compact)
                .finish(),
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum BilibiliCmd {
    /// Scan with Bilibili and save the cookie to the local SQLite database.
    Login,
    /// Remove the saved Bilibili cookie from the local SQLite database.
    Logout,
    /// Check the local Bilibili cookie shape.
    Status,
}

#[derive(Debug, Subcommand)]
pub enum WeixinCmd {
    /// Scan with Weixin and save the Yuanbao cookie to the local SQLite database.
    Login,
    /// Remove the saved Yuanbao cookie from the local SQLite database.
    Logout,
    /// Check the local Yuanbao cookie shape.
    Status,
}

#[cfg(test)]
mod tests {
    use clap::{Parser, error::ErrorKind};

    use super::{AuthCmd, Cli, Commands, SetCmd};

    #[test]
    fn weixin_login_rejects_manual_cookie_arguments() {
        let error = Cli::try_parse_from(["mogu", "weixin", "login", "hy_user=manual"])
            .expect_err("login must be QR-only");
        assert_eq!(error.kind(), ErrorKind::UnknownArgument);
    }

    #[test]
    fn wechat_stays_available_as_a_legacy_alias() {
        let error = Cli::try_parse_from(["mogu", "wechat", "login", "hy_user=manual"])
            .expect_err("legacy alias must reach the same subcommand");
        assert_eq!(error.kind(), ErrorKind::UnknownArgument);
    }

    #[test]
    fn auth_and_set_subcommands_parse_cleanly() {
        let cli = Cli::try_parse_from(["mogu", "auth", "login", "bilibili", "--bridge"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Commands::Auth {
                command: AuthCmd::Login { bridge: true, .. }
            })
        ));

        let cli = Cli::try_parse_from([
            "mogu",
            "set",
            "proxy",
            "bilibili",
            "http://127.0.0.1:7890",
            "--for",
            "download",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Some(Commands::Set {
                command: SetCmd::Proxy { clear: false, .. }
            })
        ));
        let cli = Cli::try_parse_from(["mogu", "--lang", "en", "set", "lang", "ja"]).unwrap();
        assert_eq!(cli.lang.as_deref(), Some("en"));
        assert!(matches!(
            cli.command,
            Some(Commands::Set {
                command: SetCmd::Lang {
                    locale: Some(ref code),
                    clear: false,
                }
            }) if code == "ja"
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
    fn shorthand_input_resolves_without_conflicting_with_subcommands() {
        let cli = Cli::try_parse_from([
            "mogu",
            "-v",
            "https://www.bilibili.com/video/BV1GJ411x7h7",
            "--pretty",
            "--proxy",
            "http://127.0.0.1:7890",
        ])
        .unwrap();
        assert!(cli.verbose);
        assert!(cli.command.is_none());
        assert_eq!(
            cli.input.as_deref(),
            Some("https://www.bilibili.com/video/BV1GJ411x7h7")
        );
        assert!(cli.pretty);
        assert_eq!(cli.proxy.as_deref(), Some("http://127.0.0.1:7890"));

        let sub = Cli::try_parse_from(["mogu", "-v", "doctor"]).unwrap();
        assert!(sub.verbose);
        assert!(matches!(sub.command, Some(Commands::Doctor)));
        assert!(sub.input.is_none());

        let dl = Cli::try_parse_from([
            "mogu",
            "-v",
            "download",
            "https://www.bilibili.com/video/BV1GJ411x7h7",
            "-m",
        ])
        .unwrap();
        assert!(dl.verbose);
        assert!(matches!(
            dl.command,
            Some(Commands::Download {
                save_metadata: true,
                ..
            })
        ));
        assert!(dl.input.is_none());

        let missing = Cli::try_parse_from(["mogu", "--json"])
            .expect_err("shorthand flags require an input argument");
        assert_eq!(missing.kind(), ErrorKind::MissingRequiredArgument);

        let mixed = Cli::try_parse_from(["mogu", "--json", "doctor"])
            .expect_err("shorthand flags must not mix with unrelated subcommands");
        assert_eq!(mixed.kind(), ErrorKind::MissingRequiredArgument);

        let no_args = Cli::try_parse_from(["mogu"])
            .expect_err("bare invocation should print help instead of running");
        assert_eq!(
            no_args.kind(),
            ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        );

        let cli = Cli::try_parse_from([
            "mogu",
            "https://www.bilibili.com/video/BV1GJ411x7h7",
            "--cookie",
            "SESSDATA=top_secret_cookie",
            "--proxy",
            "http://user:top_secret_pass@127.0.0.1:7890",
        ])
        .unwrap();
        let dbg = format!("{cli:?}");
        assert!(!dbg.contains("top_secret_cookie"));
        assert!(!dbg.contains("top_secret_pass"));
    }
}
