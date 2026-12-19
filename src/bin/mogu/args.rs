//! Command-line interface definitions.

use std::{ffi::OsString, fmt, path::PathBuf};

use clap::{Arg, ArgAction, Command, CommandFactory, Parser, Subcommand, ValueEnum};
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
    Best,
    Smallest,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ProxyTargetArg {
    Parse,
    Download,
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

/// Builds a `clap::Command` with all headings, usage, commands, arguments, and
/// options translated into the currently active `mogu` locale.
pub fn localized_command() -> Command {
    localized_command_for(mogu::current_locale())
}

pub fn localized_command_for(locale: mogu::Locale) -> Command {
    let cmd = Cli::command();
    localize_command(cmd, &[], locale)
}

fn localize_command(mut cmd: Command, path: &[&str], locale: mogu::Locale) -> Command {
    let t = |key: &'static str| mogu::i18n::t_for(locale, key);
    let is_root = path.is_empty();
    let heading_commands = t("cli.help.heading_commands");
    let heading_args = t("cli.help.heading_arguments");
    let heading_options = t("cli.help.heading_options");
    let usage_heading = t("cli.help.usage_heading");

    if let Some(about) = command_about_for(path, locale) {
        cmd = cmd.about(about);
    }

    let template = format!(
        "{{before-help}}{{about-with-newline}}\n{usage_heading}: {{usage}}\n\n{{all-args}}{{after-help}}"
    );
    cmd = cmd
        .help_template(template)
        .subcommand_help_heading(heading_commands)
        .disable_help_flag(true);

    if is_root {
        cmd = cmd
            .override_usage(t("cli.help.root_usage"))
            .disable_version_flag(true);
    } else {
        let usage = build_subcommand_usage(&cmd, path, locale);
        cmd = cmd.override_usage(usage);
    }

    let arg_ids: Vec<(clap::Id, bool)> = cmd
        .get_arguments()
        .map(|arg| (arg.get_id().clone(), arg.is_positional()))
        .collect();
    for (id, is_positional) in arg_ids {
        let id_str = id.as_str().to_owned();
        let heading = if is_positional {
            heading_args
        } else {
            heading_options
        };
        let help_text = arg_help_for(path, &id_str, locale);
        let value_name = arg_value_name_for(path, &id_str, locale);
        cmd = cmd.mut_arg(id, move |mut arg| {
            arg = arg.help_heading(heading);
            if let Some(text) = help_text {
                arg = arg.help(text);
            }
            if let Some(vname) = value_name {
                arg = arg.value_name(vname);
            }
            arg
        });
    }

    cmd = cmd.arg(
        Arg::new("help")
            .short('h')
            .long("help")
            .action(ArgAction::Help)
            .help(t("cli.help.opt_help"))
            .help_heading(heading_options),
    );
    if is_root {
        cmd = cmd.arg(
            Arg::new("version")
                .short('V')
                .long("version")
                .action(ArgAction::Version)
                .help(t("cli.help.opt_version"))
                .help_heading(heading_options),
        );
    }

    let sub_names: Vec<String> = cmd
        .get_subcommands()
        .map(|sub| sub.get_name().to_owned())
        .collect();
    let has_subs = !sub_names.is_empty();
    for name in sub_names {
        let mut child_path = path.to_vec();
        child_path.push(&name);
        cmd = cmd.mut_subcommand(&name, |sub| localize_command(sub, &child_path, locale));
    }

    if has_subs {
        cmd.build();
        if cmd.find_subcommand("help").is_some() {
            cmd = cmd.mut_subcommand("help", |sub| sub.about(t("cli.help.cmd_help")));
        }
    }

    cmd
}

fn build_subcommand_usage(cmd: &Command, path: &[&str], locale: mogu::Locale) -> String {
    let t = |key: &'static str| mogu::i18n::t_for(locale, key);
    let mut usage = format!("mogu {}", path.join(" "));
    let opt_label = t("cli.help.usage_options");
    usage.push_str(&format!(" [{opt_label}]"));
    for arg in cmd.get_positionals() {
        let id = arg.get_id().as_str();
        let name = arg_value_name_for(path, id, locale)
            .map(str::to_owned)
            .or_else(|| {
                arg.get_value_names()
                    .and_then(|names| names.first())
                    .map(|name| name.as_str().to_owned())
            })
            .unwrap_or_else(|| id.to_ascii_uppercase());
        if arg.is_required_set() {
            usage.push_str(&format!(" <{name}>"));
        } else {
            usage.push_str(&format!(" [{name}]"));
        }
    }
    if cmd.has_subcommands() {
        usage.push_str(&format!(" <{}>", t("cli.help.heading_commands")));
    }
    usage
}

fn command_about_for(path: &[&str], locale: mogu::Locale) -> Option<&'static str> {
    let t = |key: &'static str| mogu::i18n::t_for(locale, key);
    match path {
        [] => Some(t("cli.help.about")),
        ["resolve"] => Some(t("cli.help.cmd_resolve")),
        ["download"] => Some(t("cli.help.cmd_download")),
        ["clean-url"] => Some(t("cli.help.cmd_clean_url")),
        ["platforms"] => Some(t("cli.help.cmd_platforms")),
        ["doctor"] => Some(t("cli.help.cmd_doctor")),
        ["auth"] => Some(t("cli.help.cmd_auth")),
        ["auth", "login"] => Some(t("cli.help.cmd_auth_login")),
        ["auth", "set"] => Some(t("cli.help.cmd_auth_set")),
        ["auth", "logout"] => Some(t("cli.help.cmd_auth_logout")),
        ["auth", "status"] => Some(t("cli.help.cmd_auth_status")),
        ["set"] => Some(t("cli.help.cmd_set")),
        ["set", "lang"] => Some(t("cli.help.cmd_set_lang")),
        ["set", "proxy"] => Some(t("cli.help.cmd_set_proxy")),
        ["set", "list"] => Some(t("cli.help.cmd_set_list")),
        ["set", "show"] => Some(t("cli.help.cmd_set_show")),
        ["completions"] => Some(t("cli.help.cmd_completions")),
        ["bilibili"] => Some(t("cli.help.cmd_bilibili")),
        ["bilibili", "login"] => Some(t("cli.help.cmd_bilibili_login")),
        ["bilibili", "logout"] => Some(t("cli.help.cmd_bilibili_logout")),
        ["bilibili", "status"] => Some(t("cli.help.cmd_bilibili_status")),
        ["weixin"] => Some(t("cli.help.cmd_weixin")),
        ["weixin", "login"] => Some(t("cli.help.cmd_weixin_login")),
        ["weixin", "logout"] => Some(t("cli.help.cmd_weixin_logout")),
        ["weixin", "status"] => Some(t("cli.help.cmd_weixin_status")),
        _ => None,
    }
}

fn arg_help_for(path: &[&str], arg_id: &str, locale: mogu::Locale) -> Option<&'static str> {
    let t = |key: &'static str| mogu::i18n::t_for(locale, key);
    match (path, arg_id) {
        (_, "verbose") => Some(t("cli.help.arg_verbose")),
        (_, "lang") => Some(t("cli.help.arg_lang")),
        ([], "input") => Some(t("cli.help.arg_root_input")),
        (_, "input") => Some(t("cli.help.arg_input")),
        (["download"], "proxy") => Some(t("cli.help.arg_download_proxy")),
        (["set", "proxy"], "proxy") => Some(t("cli.help.arg_set_proxy_url")),
        (_, "proxy") => Some(t("cli.help.arg_proxy")),
        (_, "parse_proxy") => Some(t("cli.help.arg_parse_proxy")),
        (_, "cookie") => Some(t("cli.help.arg_cookie")),
        (_, "json") => Some(t("cli.help.arg_json")),
        (_, "pretty") => Some(t("cli.help.arg_pretty")),
        (_, "compact") => Some(t("cli.help.arg_compact")),
        (_, "output") => Some(t("cli.help.arg_output")),
        (_, "prefer") => Some(t("cli.help.arg_prefer")),
        (_, "source") => Some(t("cli.help.arg_source")),
        (_, "first_only") => Some(t("cli.help.arg_first_only")),
        (_, "force") => Some(t("cli.help.arg_force")),
        (_, "save_metadata") => Some(t("cli.help.arg_save_metadata")),
        (_, "connections") => Some(t("cli.help.arg_connections")),
        (_, "concurrency") => Some(t("cli.help.arg_concurrency")),
        (_, "quiet") => Some(t("cli.help.arg_quiet")),
        (_, "no_progress") => Some(t("cli.help.arg_no_progress")),
        (["platforms"], "check") => Some(t("cli.help.arg_platforms_check")),
        (["auth", "status"], "platform") => Some(t("cli.help.arg_platform_opt")),
        (_, "platform") => Some(t("cli.help.arg_platform")),
        (_, "bridge") => Some(t("cli.help.arg_auth_bridge")),
        (_, "bind") => Some(t("cli.help.arg_auth_bind")),
        (["set", "lang"], "locale") => Some(t("cli.help.arg_set_lang_locale")),
        (["set", "lang"], "clear") => Some(t("cli.help.arg_set_lang_clear")),
        (["set", "proxy"], "target") => Some(t("cli.help.arg_set_proxy_for")),
        (["set", "proxy"], "clear") => Some(t("cli.help.arg_set_proxy_clear")),
        (["completions"], "shell") => Some(t("cli.help.arg_shell")),
        _ => None,
    }
}

fn arg_value_name_for(path: &[&str], arg_id: &str, locale: mogu::Locale) -> Option<&'static str> {
    let t = |key: &'static str| mogu::i18n::t_for(locale, key);
    match (path, arg_id) {
        (_, "input") => Some(t("cli.help.val_input")),
        (_, "lang") | (["set", "lang"], "locale") => Some(t("cli.help.val_locale")),
        (_, "proxy") | (_, "parse_proxy") => Some(t("cli.help.val_proxy")),
        (_, "output") => Some(t("cli.help.val_output")),
        (_, "platform") => Some(t("cli.help.val_platform")),
        (_, "bind") => Some(t("cli.help.val_bind")),
        _ => None,
    }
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

    #[test]
    fn localized_command_renders_chinese_help_and_usage() {
        let mut cmd = super::localized_command_for(mogu::Locale::ZhCn);
        let rendered = cmd.render_help().to_string();
        assert!(rendered.contains("用法: mogu [选项] [输入] [命令]"));
        assert!(rendered.contains("命令:"));
        assert!(rendered.contains("选项:"));
        assert!(rendered.contains("参数:"));
        assert!(rendered.contains("显示帮助信息"));
        assert!(rendered.contains("显示版本信息"));

        let mut download = cmd
            .find_subcommand_mut("download")
            .expect("download subcommand")
            .clone();
        let dl_help = download.render_help().to_string();
        assert!(dl_help.contains("用法: mogu download [选项] <输入>"));
        assert!(!dl_help.contains("[OPTIONS]"));

        let mut tw = super::localized_command_for(mogu::Locale::ZhTw);
        assert!(
            tw.render_help()
                .to_string()
                .contains("用法: mogu [選項] [輸入] [命令]")
        );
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
            super::extract_cli_lang_arg(args(&["mogu", "--lang=ja", "doctor"])),
            Some("ja".to_owned())
        );
        assert_eq!(
            super::extract_cli_lang_arg(args(&["mogu", "--", "--lang", "zh-CN"])),
            None
        );
    }
}
