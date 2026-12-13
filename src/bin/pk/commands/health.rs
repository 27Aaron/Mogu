//! Health, status, and account subcommands.

use std::time::Duration;

use parse_kit::{
    CredentialStatus, Result,
    wechat::{self, WechatCredentialStatus},
};

use crate::{
    config::{self, build_kit},
    ui,
};

use super::qr;

pub fn platforms(check: bool) -> Result<()> {
    let kit = build_kit()?;
    for platform in kit.platforms() {
        ui::platform_row(
            platform.platform_id().as_str(),
            platform.display_name(),
            platform.capability_note(),
        );
    }
    if kit.wechat().is_none() {
        ui::note("set YUANBAO_COOKIE or run: pk wechat login");
    }
    if kit
        .bilibili()
        .is_some_and(|b| b.credential_status() == CredentialStatus::Absent)
    {
        ui::note("optional: BILIBILI_COOKIE or `pk bilibili login` for higher quality");
    }
    if check {
        print_health(&kit);
    }
    Ok(())
}

pub fn doctor() -> Result<()> {
    let kit = build_kit()?;
    println!("parse-kit doctor");
    println!("platforms: {}", kit.platforms().len());
    for platform in kit.platforms() {
        ui::platform_row(
            platform.platform_id().as_str(),
            platform.display_name(),
            "registered",
        );
    }
    print_health(&kit);
    Ok(())
}

fn print_health(kit: &parse_kit::ParseKit) {
    match kit.wechat() {
        None => ui::note("wechat disabled (no YUANBAO_COOKIE; run: pk wechat login)"),
        Some(wechat) => match wechat.credential_status() {
            WechatCredentialStatus::Present => {
                ui::ok("wechat", "cookie present (shape ok; not network-verified)");
            }
            WechatCredentialStatus::Incomplete => {
                ui::err(
                    "wechat",
                    "cookie incomplete (missing hy_user/token markers)",
                );
            }
            WechatCredentialStatus::Absent => {
                ui::note("wechat cookie empty");
            }
        },
    }
    if kit.douyin().is_some() {
        ui::ok("douyin", "mobile signed API");
    } else {
        ui::note("douyin disabled");
    }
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
                ui::note("bilibili anonymous (set BILIBILI_COOKIE or run: pk bilibili login)");
            }
        },
    }
}

/// Runs WeChat QR login and saves `YUANBAO_COOKIE`.
pub async fn wechat_login() -> Result<()> {
    ui::note("requesting Yuanbao WeChat QR login…");
    let session = wechat::start_web_qr_login().await?;
    qr::print_yuanbao_qr(&session);

    ui::note("open WeChat → scan → confirm");
    ui::note("waiting for scan (timeout 180s)…");
    let cookie =
        wechat::wait_web_qr_login(&session, Duration::from_secs(1), Duration::from_secs(180))
            .await?;
    config::save_yuanbao_cookie(cookie.as_str())?;
    let path = config::env_local_path();
    ui::ok(
        "login",
        format!("saved YUANBAO_COOKIE to {}", path.display()),
    );
    ui::note("next `pk` in this dir loads .env.local automatically");
    Ok(())
}

pub fn wechat_logout() -> Result<()> {
    let removed = config::clear_yuanbao_cookie()?;
    if removed {
        ui::ok("logout", "removed YUANBAO_COOKIE from .env.local");
    } else {
        ui::note("no YUANBAO_COOKIE entry in .env.local");
    }
    Ok(())
}

pub fn wechat_status() -> Result<()> {
    let kit = build_kit()?;
    match kit.wechat() {
        None => {
            ui::note("wechat disabled — set YUANBAO_COOKIE or run: pk wechat login");
        }
        Some(wechat) => match wechat.credential_status() {
            CredentialStatus::Present => {
                ui::ok(
                    "wechat",
                    "logged in (hy_user/token present; not network-verified)",
                );
            }
            CredentialStatus::Incomplete => {
                ui::err(
                    "wechat",
                    "YUANBAO_COOKIE set but missing hy_user/token markers",
                );
            }
            CredentialStatus::Absent => {
                ui::note("wechat cookie empty");
            }
        },
    }
    Ok(())
}

/// Runs Bilibili QR login and saves `BILIBILI_COOKIE`.
pub async fn bilibili_login() -> Result<()> {
    ui::note("requesting Bilibili QR login…");
    let session = parse_kit::bilibili::start_web_qr_login().await?;

    qr::print_qr_or_url(&session.url);

    ui::note("open the Bilibili app → scan → confirm");
    ui::note("waiting for scan (timeout 180s)…");

    let cookie = parse_kit::bilibili::wait_web_qr_login(
        &session.qrcode_key,
        Duration::from_secs(1),
        Duration::from_secs(180),
    )
    .await?;

    config::save_bilibili_cookie(cookie.as_str())?;
    let path = config::env_local_path();
    ui::ok(
        "login",
        format!("saved BILIBILI_COOKIE to {}", path.display()),
    );
    ui::note("reload shell env if needed; next `pk` in this dir loads .env.local automatically");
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
                ui::note("bilibili anonymous — set BILIBILI_COOKIE or run: pk bilibili login");
            }
        },
    }
    Ok(())
}
