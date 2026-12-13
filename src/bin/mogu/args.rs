//! Command-line interface definitions.

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "mogu",
    version,
    about = "Mogu CLI — resolve and download social media posts"
)]
pub struct Cli {
    /// Enable tracing; uses RUST_LOG when set.
    #[arg(long, short = 'v', global = true)]
    pub verbose: bool,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Prefer {
    /// Try the highest-quality source first.
    Best,
    /// Try the smallest source first.
    Smallest,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Resolve a share URL or pasted share text.
    Resolve {
        /// Share URL or pasted share text.
        input: String,
        /// Emit the complete result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Resolve and download a playable video or image set.
    Download {
        /// Share URL or pasted share text.
        input: String,
        /// Output directory; defaults to `OUTPUT_DIR` or `./downloads`.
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
    /// Check local credentials and registered platforms.
    Doctor,
    /// Bilibili account helpers.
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
pub enum BilibiliCmd {
    /// Scan with Bilibili and save the cookie to `.env.local`.
    Login,
    /// Remove `BILIBILI_COOKIE` from `.env.local`.
    Logout,
    /// Check the local Bilibili cookie shape.
    Status,
}

#[derive(Debug, Subcommand)]
pub enum WeixinCmd {
    /// Scan with Weixin and save the Yuanbao cookie to `.env.local`.
    Login,
    /// Remove `YUANBAO_COOKIE` from `.env.local`.
    Logout,
    /// Check the local Yuanbao cookie shape.
    Status,
}

#[cfg(test)]
mod tests {
    use clap::{Parser, error::ErrorKind};

    use super::Cli;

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
}
