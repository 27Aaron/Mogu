use std::{io, process::Command, time::Duration};

use clap::CommandFactory;
use clap_complete::Shell;
use mogu::{
    CookieCredential, CredentialStatus, Error, PLATFORM_AUTH_SPECS, PlatformId, QrLoginMode,
    Result, assess_cookie_for_platform, platform_auth_spec,
    weixin_channels::{self, WeixinChannelsCredentialStatus},
};

use crate::{
    args::Cli,
    config::{self, ProxyStore, ProxyTarget, build_kit},
    output::print_json_value,
    ui,
};

use super::{qr, qr_bridge};

pub fn platforms(check: bool) -> Result<()> {
    let kit = build_kit()?;
    for platform in kit.platforms() {
        ui::platform_row(
            platform.platform_id().as_str(),
            platform.display_name(),
            platform.capability_note(),
        );
    }
    if kit
        .bilibili()
        .is_some_and(|b| b.credential_status() == CredentialStatus::Absent)
    {
        ui::note("optional: BILIBILI_COOKIE or `mogu auth login bilibili` for higher quality");
    }
    if kit.weixin_channels().is_none() {
        ui::note("set YUANBAO_COOKIE or run: mogu auth login weixin_channels");
    }
    if check {
        print_health(&kit);
    }
    Ok(())
}

pub fn doctor() -> Result<()> {
    let kit = build_kit()?;
    println!("mogu doctor");
    println!("platforms: {}", kit.platforms().len());
    for platform in kit.platforms() {
        ui::platform_row(
            platform.platform_id().as_str(),
            platform.display_name(),
            "registered",
        );
    }
    print_health(&kit);
    print_external_tools();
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
    let spec = platform_auth_spec(platform)
        .ok_or_else(|| Error::Config(format!("平台 {} 目前無需登入憑證", platform.as_str())))?;

    if !force_bridge && spec.qr_mode == QrLoginMode::Native {
        match platform {
            PlatformId::Bilibili => return bilibili_login().await,
            PlatformId::WeixinChannels => return weixin_login().await,
            _ => {}
        }
    }

    ui::note(format!(
        "啟動 {} 本機一次性掃碼橋接登入…",
        platform.display_name()
    ));
    let _cookie = qr_bridge::run_local_qr_bridge(spec, bind, move |credential| {
        config::save_platform_cookie(platform, credential.as_str()).map(|_| ())
    })
    .await?;
    let env_key = spec.env_var;
    let path = config::env_local_path();
    ui::ok("login", format!("已儲存 {env_key} 至 {}", path.display()));
    ui::note("下次於此目錄執行 `mogu` 會自動載入 .env.local");
    Ok(())
}

pub fn auth_set(platform_raw: &str) -> Result<()> {
    let platform = parse_platform_id(platform_raw)?;
    let spec = platform_auth_spec(platform)
        .ok_or_else(|| Error::Config(format!("平台 {} 目前無需登入憑證", platform.as_str())))?;
    ui::note(spec.cookie_guide);
    let raw = rpassword::prompt_password(format!(
        "請輸入 {} Cookie（輸入內容已隱藏，支援 Header 或 JSON）：",
        platform.display_name()
    ))
    .map_err(|error| Error::Terminal(format!("無法讀取終端機輸入：{error}")))?;
    let credential = CookieCredential::parse_flexible(&raw)?;
    if assess_cookie_for_platform(platform, Some(credential.as_str()))
        == CredentialStatus::Incomplete
    {
        return Err(Error::Config(format!(
            "{} Cookie 缺少必要欄位（{}）",
            platform.display_name(),
            spec.cookie_guide
        )));
    }
    let env_key = config::save_platform_cookie(platform, credential.as_str())?;
    let path = config::env_local_path();
    ui::ok("auth", format!("已儲存 {env_key} 至 {}", path.display()));
    Ok(())
}

pub fn auth_logout(platform_raw: &str) -> Result<()> {
    let platform = parse_platform_id(platform_raw)?;
    let (env_key, removed) = config::clear_platform_cookie(platform)?;
    if removed {
        ui::ok("logout", format!("已從 .env.local 移除 {env_key}"));
    } else {
        ui::note(format!(".env.local 中沒有 {env_key}"));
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
        ui::note(format!("{} 無需登入憑證", platform.as_str()));
        return Ok(());
    };
    let cookie = config::load_platform_cookie(platform)?;
    let mode_label = match spec.qr_mode {
        QrLoginMode::Native => "原生掃碼",
        QrLoginMode::BridgeOnly => "本機掃碼橋接",
    };
    match assess_cookie_for_platform(platform, cookie.as_deref()) {
        CredentialStatus::Present => ui::ok(
            platform.as_str(),
            format!(
                "已設定 {}（格式正常；未經網路驗證，支援{mode_label}）",
                spec.env_var
            ),
        ),
        CredentialStatus::Incomplete => ui::err(
            platform.as_str(),
            format!("{} 格式不完整（{}）", spec.env_var, spec.cookie_guide),
        ),
        CredentialStatus::Absent => ui::note(format!(
            "{} 未登入（可執行：mogu auth login {}）",
            platform.as_str(),
            platform.as_str()
        )),
    }
    Ok(())
}

pub fn set_proxy(
    platform_raw: &str,
    proxy: Option<&str>,
    target: ProxyTarget,
    clear: bool,
) -> Result<()> {
    let platform = parse_platform_id(platform_raw)?;
    let store = ProxyStore::default_store();
    let label = proxy_target_label(target);
    if clear {
        if proxy.is_some() {
            return Err(Error::Config("清除代理時不需要提供代理位址".into()));
        }
        if store.clear_proxy(platform, target)? {
            ui::ok("proxy", format!("已清除 {} 的{label}", platform.as_str()));
        } else {
            ui::note(format!("{} 尚未設定{label}", platform.as_str()));
        }
        return Ok(());
    }
    let raw = proxy.ok_or_else(|| {
        Error::Config(format!(
            "缺少代理位址，範例：mogu set proxy {} http://127.0.0.1:7890",
            platform.as_str()
        ))
    })?;
    let saved = store.set_proxy(platform, raw, target)?;
    ui::ok(
        "proxy",
        format!(
            "已設定 {} 的{label}：{}://{}",
            platform.as_str(),
            saved.scheme(),
            saved.host_str().unwrap_or("-")
        ),
    );
    Ok(())
}

pub fn set_list(json: bool, pretty: bool) -> Result<()> {
    let stored_proxies = ProxyStore::default_store().load_all()?;
    let mut rows = Vec::with_capacity(PlatformId::ALL.len());
    for platform in PlatformId::ALL {
        let proxy_cfg = stored_proxies
            .get(platform.as_str())
            .cloned()
            .unwrap_or_default();
        let has_cookie =
            config::load_platform_cookie(platform)?.is_some_and(|c| !c.trim().is_empty());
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
    let store = ProxyStore::default_store();
    let proxy_cfg = store.get_platform(platform)?;
    let has_cookie = config::load_platform_cookie(platform)?.is_some_and(|c| !c.trim().is_empty());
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
        row["parse_proxy"].as_str().unwrap_or("未設定"),
    );
    ui::ok(
        "download_proxy",
        row["download_proxy"].as_str().unwrap_or("未設定"),
    );
    ui::ok("cookie", if has_cookie { "已儲存" } else { "未儲存" });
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
        ProxyTarget::Parse => "解析代理",
        ProxyTarget::Download => "下載代理",
        ProxyTarget::All => "解析與下載代理",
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
        Error::Config(format!("未知的平台：{raw}（可用：{available}）"))
    })
}

fn print_external_tools() {
    for (tool, flag) in [
        ("ffprobe", "-version"),
        ("ffmpeg", "-version"),
        ("yt-dlp", "--version"),
    ] {
        match Command::new(tool).arg(flag).output() {
            Ok(output) if output.status.success() => {
                let first_line = String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .next()
                    .unwrap_or("available")
                    .trim()
                    .to_owned();
                ui::ok(tool, first_line);
            }
            _ => {
                ui::note(format!("{tool} not found in PATH"));
            }
        }
    }
}

fn print_health(kit: &mogu::Mogu) {
    match kit.bilibili() {
        None => ui::note("bilibili disabled"),
        Some(bilibili) => match bilibili.credential_status() {
            CredentialStatus::Present => {
                ui::ok(
                    "bilibili",
                    "cookie present (shape ok; not network-verified)",
                );
            }
            CredentialStatus::Incomplete => {
                ui::err("bilibili", "cookie incomplete (missing SESSDATA)");
            }
            CredentialStatus::Absent => {
                ui::note("bilibili anonymous (set BILIBILI_COOKIE or run: mogu bilibili login)");
            }
        },
    }
    if kit.douyin().is_some() {
        ui::ok("douyin", "mobile signed API");
    } else {
        ui::note("douyin disabled");
    }
    match kit.weixin_channels() {
        None => ui::note("weixin_channels disabled (no YUANBAO_COOKIE; run: mogu weixin login)"),
        Some(channels) => match channels.credential_status() {
            WeixinChannelsCredentialStatus::Present => {
                ui::ok(
                    "weixin_channels",
                    "cookie present (shape ok; not network-verified)",
                );
            }
            WeixinChannelsCredentialStatus::Incomplete => {
                ui::err(
                    "weixin_channels",
                    "cookie incomplete (missing hy_user/token markers)",
                );
            }
            WeixinChannelsCredentialStatus::Absent => {
                ui::note("weixin_channels cookie empty");
            }
        },
    }
}

/// Runs Weixin QR login and saves `YUANBAO_COOKIE`.
pub async fn weixin_login() -> Result<()> {
    let proxy = ProxyStore::default_store()
        .get_platform(PlatformId::WeixinChannels)?
        .parse_proxy
        .as_deref()
        .map(mogu::validate_proxy_url)
        .transpose()?;
    ui::note("requesting Yuanbao Weixin QR login…");
    let session = weixin_channels::start_web_qr_login_with_proxy(proxy.as_ref()).await?;
    qr::print_yuanbao_qr(&session);

    ui::note("open Weixin → scan → confirm");
    ui::note("waiting for scan (timeout 180s)…");
    let cookie = weixin_channels::wait_web_qr_login(
        &session,
        Duration::from_secs(1),
        Duration::from_secs(180),
    )
    .await?;
    config::save_yuanbao_cookie(cookie.as_str())?;
    let path = config::env_local_path();
    ui::ok(
        "login",
        format!("saved YUANBAO_COOKIE to {}", path.display()),
    );
    ui::note("next `mogu` in this dir loads .env.local automatically");
    Ok(())
}

pub fn weixin_logout() -> Result<()> {
    let removed = config::clear_yuanbao_cookie()?;
    if removed {
        ui::ok("logout", "removed YUANBAO_COOKIE from .env.local");
    } else {
        ui::note("no YUANBAO_COOKIE entry in .env.local");
    }
    Ok(())
}

pub fn weixin_status() -> Result<()> {
    let kit = build_kit()?;
    match kit.weixin_channels() {
        None => {
            ui::note("weixin_channels disabled — set YUANBAO_COOKIE or run: mogu weixin login");
        }
        Some(channels) => match channels.credential_status() {
            CredentialStatus::Present => {
                ui::ok(
                    "weixin_channels",
                    "logged in (hy_user/token present; not network-verified)",
                );
            }
            CredentialStatus::Incomplete => {
                ui::err(
                    "weixin_channels",
                    "YUANBAO_COOKIE set but missing hy_user/token markers",
                );
            }
            CredentialStatus::Absent => {
                ui::note("weixin_channels cookie empty");
            }
        },
    }
    Ok(())
}

/// Runs Bilibili QR login and saves `BILIBILI_COOKIE`.
pub async fn bilibili_login() -> Result<()> {
    let proxy = ProxyStore::default_store()
        .get_platform(PlatformId::Bilibili)?
        .parse_proxy
        .as_deref()
        .map(mogu::validate_proxy_url)
        .transpose()?;
    ui::note("requesting Bilibili QR login…");
    let session = mogu::bilibili::start_web_qr_login_with_proxy(proxy.as_ref()).await?;

    qr::print_qr_or_url(&session.url);

    ui::note("open the Bilibili app → scan → confirm");
    ui::note("waiting for scan (timeout 180s)…");

    let cookie = mogu::bilibili::wait_web_qr_login_with_proxy(
        &session.qrcode_key,
        Duration::from_secs(1),
        Duration::from_secs(180),
        proxy.as_ref(),
    )
    .await?;

    config::save_bilibili_cookie(cookie.as_str())?;
    let path = config::env_local_path();
    ui::ok(
        "login",
        format!("saved BILIBILI_COOKIE to {}", path.display()),
    );
    ui::note("reload shell env if needed; next `mogu` in this dir loads .env.local automatically");
    Ok(())
}

pub fn bilibili_logout() -> Result<()> {
    let removed = config::clear_bilibili_cookie()?;
    if removed {
        ui::ok("logout", "removed BILIBILI_COOKIE from .env.local");
    } else {
        ui::note("no BILIBILI_COOKIE entry in .env.local");
    }
    Ok(())
}

pub fn bilibili_status() -> Result<()> {
    let kit = build_kit()?;
    match kit.bilibili() {
        None => ui::note("bilibili not registered"),
        Some(bilibili) => match bilibili.credential_status() {
            CredentialStatus::Present => {
                ui::ok(
                    "bilibili",
                    "logged in (SESSDATA present; not network-verified)",
                );
            }
            CredentialStatus::Incomplete => {
                ui::err("bilibili", "BILIBILI_COOKIE set but missing SESSDATA");
            }
            CredentialStatus::Absent => {
                ui::note("bilibili anonymous — set BILIBILI_COOKIE or run: mogu bilibili login");
            }
        },
    }
    Ok(())
}
