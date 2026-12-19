use std::{io, time::Duration};

use clap::CommandFactory;
use clap_complete::Shell;
use mogu::{
    CookieCredential, CredentialStatus, Error, PLATFORM_AUTH_SPECS, PlatformId, QrLoginMode,
    Result, assess_cookie_for_platform, platform_auth_spec, weixin_channels,
};

use crate::{
    args::Cli,
    config::{self, ProxyTarget, StateStore},
    output::print_json_value,
    ui,
};

use super::{qr, qr_bridge};

pub fn platforms(check: bool) -> Result<()> {
    for spec in mogu::PLATFORM_SPECS {
        let id = spec.id();
        ui::platform_row(id.as_str(), id.display_name(), spec.capability_note());
    }
    let bili_cookie = config::load_platform_cookie(PlatformId::Bilibili)?;
    if assess_cookie_for_platform(PlatformId::Bilibili, bili_cookie.as_deref())
        == CredentialStatus::Absent
    {
        ui::note(mogu::t("cli.platforms.bilibili_hint"));
    }
    let wx_cookie = config::load_platform_cookie(PlatformId::WeixinChannels)?;
    if assess_cookie_for_platform(PlatformId::WeixinChannels, wx_cookie.as_deref())
        == CredentialStatus::Absent
    {
        ui::note(mogu::t("cli.platforms.weixin_hint"));
    }
    if check {
        print_health()?;
    }
    Ok(())
}

pub async fn doctor() -> Result<()> {
    println!("{}", mogu::t("cli.doctor.header"));
    let count = mogu::PLATFORM_SPECS.len().to_string();
    println!(
        "{}",
        mogu::tf("cli.doctor.registered_count", &[("count", &count)])
    );
    for spec in mogu::PLATFORM_SPECS {
        let id = spec.id();
        ui::platform_row(
            id.as_str(),
            id.display_name(),
            mogu::t("cli.doctor.registered"),
        );
    }
    print_health()?;
    print_external_tools().await;
    Ok(())
}

pub fn clean_url(input: &str, json: bool) -> Result<()> {
    let (platform, url) = config::match_platform_static(input)?;
    if json {
        let value = serde_json::json!({
            "platform": platform,
            "url": url.as_str(),
        });
        print_json_value(&value, true)
    } else {
        println!("{url}");
        Ok(())
    }
}

pub fn completions(shell: Shell) -> Result<()> {
    let mut cmd = Cli::command();
    clap_complete::generate(shell, &mut cmd, "mogu", &mut io::stdout());
    Ok(())
}

pub async fn auth_login(platform_raw: &str, force_bridge: bool, bind: Option<&str>) -> Result<()> {
    let platform = parse_platform_id(platform_raw)?;
    let spec = platform_auth_spec(platform).ok_or_else(|| {
        Error::Config(mogu::tf(
            "cli.auth.not_required",
            &[("platform", platform.as_str())],
        ))
    })?;

    if !force_bridge && spec.qr_mode == QrLoginMode::Native {
        match platform {
            PlatformId::Bilibili => return bilibili_login().await,
            PlatformId::WeixinChannels => return weixin_login().await,
            _ => {}
        }
    }

    ui::note(mogu::tf(
        "cli.auth.bridge_starting",
        &[("platform", platform.display_name())],
    ));
    let _cookie = qr_bridge::run_local_qr_bridge(spec, bind, move |credential| {
        config::save_platform_cookie(platform, credential.as_str())
    })
    .await?;
    let path = config::db_path();
    ui::ok(
        mogu::t("cli.action.login"),
        mogu::tf(
            "cli.auth.db_saved",
            &[
                ("platform", platform.display_name()),
                ("path", &path.display().to_string()),
            ],
        ),
    );
    ui::note(mogu::t("cli.auth.db_autoload"));
    Ok(())
}

pub fn auth_set(platform_raw: &str) -> Result<()> {
    let platform = parse_platform_id(platform_raw)?;
    let spec = platform_auth_spec(platform).ok_or_else(|| {
        Error::Config(mogu::tf(
            "cli.auth.not_required",
            &[("platform", platform.as_str())],
        ))
    })?;
    ui::note(spec.cookie_guide());
    let raw = rpassword::prompt_password(mogu::tf(
        "cli.auth.cookie_prompt",
        &[("platform", platform.display_name())],
    ))
    .map_err(|error| {
        Error::Terminal(mogu::tf(
            "cli.auth.read_input_failed",
            &[("error", &error.to_string())],
        ))
    })?;
    let credential = CookieCredential::parse_flexible(&raw)?;
    if assess_cookie_for_platform(platform, Some(credential.as_str()))
        == CredentialStatus::Incomplete
    {
        return Err(Error::Config(mogu::tf(
            "cli.auth.cookie_missing_fields",
            &[
                ("platform", platform.display_name()),
                ("guide", spec.cookie_guide()),
            ],
        )));
    }
    config::save_platform_cookie(platform, credential.as_str())?;
    let path = config::db_path();
    ui::ok(
        "auth",
        mogu::tf(
            "cli.auth.db_saved",
            &[
                ("platform", platform.display_name()),
                ("path", &path.display().to_string()),
            ],
        ),
    );
    Ok(())
}

pub fn auth_logout(platform_raw: &str) -> Result<()> {
    let platform = parse_platform_id(platform_raw)?;
    let removed = config::clear_platform_cookie(platform)?;
    if removed {
        ui::ok(
            mogu::t("cli.action.logout"),
            mogu::tf(
                "cli.auth.db_removed",
                &[("platform", platform.display_name())],
            ),
        );
    } else {
        ui::note(mogu::tf(
            "cli.auth.db_missing",
            &[("platform", platform.display_name())],
        ));
    }
    Ok(())
}

pub fn auth_status(platform_raw: Option<&str>) -> Result<()> {
    if let Some(raw) = platform_raw {
        let platform = parse_platform_id(raw)?;
        print_platform_auth_status(platform)?;
        return Ok(());
    }
    for spec in PLATFORM_AUTH_SPECS {
        print_platform_auth_status(spec.platform)?;
    }
    Ok(())
}

fn print_platform_auth_status(platform: PlatformId) -> Result<()> {
    let Some(spec) = platform_auth_spec(platform) else {
        ui::note(mogu::tf(
            "cli.auth.not_required_short",
            &[("platform", platform.as_str())],
        ));
        return Ok(());
    };
    let cookie = config::load_platform_cookie(platform)?;
    let mode_label = match spec.qr_mode {
        QrLoginMode::Native => mogu::t("cli.auth.mode_native"),
        QrLoginMode::BridgeOnly => mogu::t("cli.auth.mode_bridge"),
    };
    match assess_cookie_for_platform(platform, cookie.as_deref()) {
        CredentialStatus::Present => ui::ok(
            platform.as_str(),
            mogu::tf(
                "cli.auth.status_present",
                &[("platform", platform.display_name()), ("mode", mode_label)],
            ),
        ),
        CredentialStatus::Incomplete => ui::err(
            platform.as_str(),
            mogu::tf(
                "cli.auth.status_incomplete",
                &[
                    ("platform", platform.display_name()),
                    ("guide", spec.cookie_guide()),
                ],
            ),
        ),
        CredentialStatus::Absent => ui::note(mogu::tf(
            "cli.auth.not_logged_in",
            &[("platform", platform.as_str())],
        )),
    }
    Ok(())
}

pub fn set_lang(lang: Option<&str>, clear: bool) -> Result<()> {
    let store = StateStore::default_store();
    if clear {
        if lang.is_some() {
            return Err(Error::Config(mogu::t("cli.lang.clear_with_value").into()));
        }
        if store.clear_lang()? {
            ui::ok("lang", mogu::t("cli.lang.cleared"));
        } else {
            ui::note(mogu::t("cli.lang.not_set"));
        }
        return Ok(());
    }
    let Some(raw) = lang else {
        let current = mogu::current_locale();
        ui::ok(
            "lang",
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
        "lang",
        mogu::tf(
            "cli.lang.set_ok",
            &[("code", locale.code()), ("name", locale.native_name())],
        ),
    );
    Ok(())
}

pub fn set_proxy(
    platform_raw: &str,
    proxy: Option<&str>,
    target: ProxyTarget,
    clear: bool,
) -> Result<()> {
    let platform = parse_platform_id(platform_raw)?;
    let store = StateStore::default_store();
    let label = proxy_target_label(target);
    if clear {
        if proxy.is_some() {
            return Err(Error::Config(mogu::t("cli.proxy.clear_with_url").into()));
        }
        if store.clear_proxy(platform, target)? {
            ui::ok(
                "proxy",
                mogu::tf(
                    "cli.proxy.cleared",
                    &[("platform", platform.as_str()), ("target", label)],
                ),
            );
        } else {
            ui::note(mogu::tf(
                "cli.proxy.not_set",
                &[("platform", platform.as_str()), ("target", label)],
            ));
        }
        return Ok(());
    }
    let raw = proxy.ok_or_else(|| {
        Error::Config(mogu::tf(
            "cli.proxy.missing_url",
            &[("platform", platform.as_str())],
        ))
    })?;
    let saved = store.set_proxy(platform, raw, target)?;
    ui::ok(
        "proxy",
        mogu::tf(
            "cli.proxy.set_ok",
            &[
                ("platform", platform.as_str()),
                ("target", label),
                ("scheme", saved.scheme()),
                ("host", saved.host_str().unwrap_or("-")),
            ],
        ),
    );
    Ok(())
}

pub fn set_list(json: bool, pretty: bool) -> Result<()> {
    let store = StateStore::default_store();
    let stored_proxies = store.load_all_proxies()?;
    let stored_cookies = store.load_cookie_platforms()?;
    let mut rows = Vec::with_capacity(PlatformId::ALL.len());
    for platform in PlatformId::ALL {
        let proxy_cfg = stored_proxies
            .get(platform.as_str())
            .cloned()
            .unwrap_or_default();
        let has_cookie = stored_cookies.contains(platform.as_str());
        rows.push(serde_json::json!({
            "id": platform.as_str(),
            "name": platform.display_name(),
            "parse_proxy": proxy_cfg.parse_proxy.as_deref().map(redact_proxy_display),
            "download_proxy": proxy_cfg.download_proxy.as_deref().map(redact_proxy_display),
            "cookie": has_cookie,
        }));
    }
    if json {
        return print_json_value(&serde_json::Value::Array(rows), pretty);
    }
    for row in &rows {
        let id = row["id"].as_str().unwrap_or("-");
        let name = row["name"].as_str().unwrap_or("-");
        let parse_mark = if row["parse_proxy"].is_string() {
            "✓"
        } else {
            "✗"
        };
        let dl_mark = if row["download_proxy"].is_string() {
            "✓"
        } else {
            "✗"
        };
        let ck_mark = if row["cookie"].as_bool().unwrap_or(false) {
            "✓"
        } else {
            "✗"
        };
        ui::platform_row(
            id,
            name,
            &format!("parse_proxy:{parse_mark}  download_proxy:{dl_mark}  cookie:{ck_mark}"),
        );
    }
    Ok(())
}

pub fn set_show(platform_raw: &str, json: bool, pretty: bool) -> Result<()> {
    let platform = parse_platform_id(platform_raw)?;
    let (proxy_cfg, cookie) = StateStore::default_store().get_platform_state(platform)?;
    let has_cookie = cookie.is_some();
    let row = serde_json::json!({
        "id": platform.as_str(),
        "name": platform.display_name(),
        "parse_proxy": proxy_cfg.parse_proxy.as_deref().map(redact_proxy_display),
        "download_proxy": proxy_cfg.download_proxy.as_deref().map(redact_proxy_display),
        "cookie": has_cookie,
    });
    if json {
        return print_json_value(&row, pretty);
    }
    ui::ok(
        "platform",
        format!("{} ({})", platform.as_str(), platform.display_name()),
    );
    ui::ok(
        "parse_proxy",
        row["parse_proxy"]
            .as_str()
            .unwrap_or_else(|| mogu::t("cli.show.not_set")),
    );
    ui::ok(
        "download_proxy",
        row["download_proxy"]
            .as_str()
            .unwrap_or_else(|| mogu::t("cli.show.not_set")),
    );
    ui::ok(
        "cookie",
        if has_cookie {
            mogu::t("cli.show.saved")
        } else {
            mogu::t("cli.show.not_saved")
        },
    );
    Ok(())
}

fn redact_proxy_display(raw: &str) -> String {
    let Ok(mut url) = url::Url::parse(raw) else {
        return "<invalid>".into();
    };
    if !url.username().is_empty() || url.password().is_some() {
        let _ = url.set_username("***");
        let _ = url.set_password(Some("***"));
    }
    url.to_string()
}

fn proxy_target_label(target: ProxyTarget) -> &'static str {
    match target {
        ProxyTarget::Parse => mogu::t("cli.proxy.target_parse"),
        ProxyTarget::Download => mogu::t("cli.proxy.target_download"),
        ProxyTarget::All => mogu::t("cli.proxy.target_all"),
    }
}

fn parse_platform_id(raw: &str) -> Result<PlatformId> {
    let normalized = raw.trim().to_ascii_lowercase();
    PlatformId::parse(&normalized).ok_or_else(|| {
        let available = PlatformId::ALL
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        Error::Config(mogu::tf(
            "cli.platforms.unknown",
            &[("raw", raw), ("available", &available)],
        ))
    })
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
                .unwrap_or_else(|| mogu::t("cli.doctor.tool_available"))
                .trim()
                .to_owned();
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
            ToolStatus::Available(version) => ui::ok(tool, version),
            ToolStatus::Timeout => ui::note(mogu::tf("cli.doctor.tool_timeout", &[("tool", tool)])),
            ToolStatus::Missing => ui::note(mogu::tf("cli.doctor.tool_missing", &[("tool", tool)])),
        }
    }
}

fn print_health() -> Result<()> {
    for spec in PLATFORM_AUTH_SPECS {
        print_platform_auth_status(spec.platform)?;
    }
    Ok(())
}

/// Runs Weixin QR login and saves the Yuanbao cookie in SQLite.
pub async fn weixin_login() -> Result<()> {
    let proxy = config::resolve_parse_proxy(PlatformId::WeixinChannels)?;
    ui::note(mogu::t("cli.auth.weixin_requesting"));
    let session = weixin_channels::start_web_qr_login_with_proxy(proxy.as_ref()).await?;
    qr::print_yuanbao_qr(&session);

    ui::note(mogu::t("cli.auth.weixin_open_app"));
    ui::note(mogu::t("cli.auth.waiting_scan"));
    let cookie = weixin_channels::wait_web_qr_login(
        &session,
        Duration::from_secs(1),
        Duration::from_secs(180),
    )
    .await?;
    config::save_platform_cookie(PlatformId::WeixinChannels, cookie.as_str())?;
    let path = config::db_path();
    ui::ok(
        mogu::t("cli.action.login"),
        mogu::tf(
            "cli.auth.db_saved",
            &[
                ("platform", PlatformId::WeixinChannels.display_name()),
                ("path", &path.display().to_string()),
            ],
        ),
    );
    ui::note(mogu::t("cli.auth.db_autoload"));
    Ok(())
}

pub fn weixin_logout() -> Result<()> {
    let removed = config::clear_platform_cookie(PlatformId::WeixinChannels)?;
    if removed {
        ui::ok(
            mogu::t("cli.action.logout"),
            mogu::tf(
                "cli.auth.db_removed",
                &[("platform", PlatformId::WeixinChannels.display_name())],
            ),
        );
    } else {
        ui::note(mogu::tf(
            "cli.auth.db_missing",
            &[("platform", PlatformId::WeixinChannels.display_name())],
        ));
    }
    Ok(())
}

pub fn weixin_status() -> Result<()> {
    print_platform_auth_status(PlatformId::WeixinChannels)
}

/// Runs Bilibili QR login and saves the cookie in SQLite.
pub async fn bilibili_login() -> Result<()> {
    let proxy = config::resolve_parse_proxy(PlatformId::Bilibili)?;
    ui::note(mogu::t("cli.auth.bilibili_requesting"));
    let session = mogu::bilibili::start_web_qr_login_with_proxy(proxy.as_ref()).await?;

    qr::print_qr_or_url(&session.url);

    ui::note(mogu::t("cli.auth.bilibili_open_app"));
    ui::note(mogu::t("cli.auth.waiting_scan"));

    let cookie = mogu::bilibili::wait_web_qr_login_with_proxy(
        &session.qrcode_key,
        Duration::from_secs(1),
        Duration::from_secs(180),
        proxy.as_ref(),
    )
    .await?;

    config::save_platform_cookie(PlatformId::Bilibili, cookie.as_str())?;
    let path = config::db_path();
    ui::ok(
        mogu::t("cli.action.login"),
        mogu::tf(
            "cli.auth.db_saved",
            &[
                ("platform", PlatformId::Bilibili.display_name()),
                ("path", &path.display().to_string()),
            ],
        ),
    );
    ui::note(mogu::t("cli.auth.db_autoload"));
    Ok(())
}

pub fn bilibili_logout() -> Result<()> {
    let removed = config::clear_platform_cookie(PlatformId::Bilibili)?;
    if removed {
        ui::ok(
            mogu::t("cli.action.logout"),
            mogu::tf(
                "cli.auth.db_removed",
                &[("platform", PlatformId::Bilibili.display_name())],
            ),
        );
    } else {
        ui::note(mogu::tf(
            "cli.auth.db_missing",
            &[("platform", PlatformId::Bilibili.display_name())],
        ));
    }
    Ok(())
}

pub fn bilibili_status() -> Result<()> {
    print_platform_auth_status(PlatformId::Bilibili)
}
