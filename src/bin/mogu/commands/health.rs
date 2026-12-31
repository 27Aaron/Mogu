use std::{io, time::Duration};

use clap::CommandFactory;
use clap_complete::Shell;
use mogu::{Error, Result};

use crate::{
    args::Cli,
    config::{self, StateStore},
    ui,
};

pub fn completions(shell: Shell) -> Result<()> {
    let mut cmd = Cli::command();
    clap_complete::generate(shell, &mut cmd, "mogu", &mut io::stdout());
    Ok(())
}

pub fn set_lang(lang: Option<&str>, clear: bool) -> Result<()> {
    let store = StateStore::default_store();
    if clear {
        if lang.is_some() {
            return Err(Error::Config(mogu::t("cli.lang.clear_with_value").into()));
        }
        if store.clear_lang()? {
            ui::ok(mogu::t("cli.label.lang"), mogu::t("cli.lang.cleared"));
        } else {
            ui::note(mogu::t("cli.lang.not_set"));
        }
        return Ok(());
    }
    let Some(raw) = lang else {
        let current = mogu::current_locale();
        ui::ok(
            mogu::t("cli.label.lang"),
            mogu::tf(
                "cli.lang.current",
                &[("code", current.code()), ("name", current.native_name())],
            ),
        );
        return Ok(());
    };
    let locale = config::parse_locale(raw)?;
    store.set_lang(locale)?;
    mogu::set_locale(locale);
    ui::ok(
        mogu::t("cli.label.lang"),
        mogu::tf(
            "cli.lang.set_ok",
            &[("code", locale.code()), ("name", locale.native_name())],
        ),
    );
    Ok(())
}

pub async fn doctor() -> Result<()> {
    println!("{}", mogu::t("cli.doctor.header"));
    ui::section(mogu::t("cli.doctor.section_tools"));
    print_external_tools().await;
    Ok(())
}

async fn probe_external_tool(
    label: &'static str,
    binary: std::path::PathBuf,
    flag: &'static str,
) -> (&'static str, ToolStatus) {
    let mut cmd = tokio::process::Command::new(binary);
    cmd.arg(flag).kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(5), cmd.output()).await {
        Ok(Ok(output)) if output.status.success() => {
            let first_line = String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| mogu::t("cli.doctor.tool_available").to_owned());
            (label, ToolStatus::Available(first_line))
        }
        Err(_) => (label, ToolStatus::Timeout),
        _ => (label, ToolStatus::Missing),
    }
}

enum ToolStatus {
    Available(String),
    Timeout,
    Missing,
}

async fn print_external_tools() {
    let (ffprobe, ffmpeg, ytdlp) = tokio::join!(
        probe_external_tool("ffprobe", config::ffprobe_binary(), "-version"),
        probe_external_tool("ffmpeg", std::path::PathBuf::from("ffmpeg"), "-version"),
        probe_external_tool("yt-dlp", config::ytdlp_binary(), "--version"),
    );
    for (tool, status) in [ffprobe, ffmpeg, ytdlp] {
        match status {
            ToolStatus::Available(version) => ui::status_row(ui::RowTone::Ok, tool, version),
            ToolStatus::Timeout => ui::status_row(
                ui::RowTone::Note,
                tool,
                mogu::tf("cli.doctor.tool_timeout", &[("tool", tool)]),
            ),
            ToolStatus::Missing => ui::status_row(
                ui::RowTone::Note,
                tool,
                mogu::tf("cli.doctor.tool_missing", &[("tool", tool)]),
            ),
        }
    }
}
