//! Health, status, and account subcommands.

use std::time::Duration;

use mogu::{
    CredentialStatus, Result,
    weixin_channels::{self, WeixinChannelsCredentialStatus},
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
    if kit
        .bilibili()
        .is_some_and(|b| b.credential_status() == CredentialStatus::Absent)
    {
        ui::note("optional: BILIBILI_COOKIE or `mogu bilibili login` for higher quality");
    }
    if kit.weixin_channels().is_none() {
        ui::note("set YUANBAO_COOKIE or run: mogu weixin login");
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
    Ok(())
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
    ui::note("requesting Yuanbao Weixin QR login…");
    let session = weixin_channels::start_web_qr_login().await?;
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
    ui::note("requesting Bilibili QR login…");
    let session = mogu::bilibili::start_web_qr_login().await?;

    qr::print_qr_or_url(&session.url);

    ui::note("open the Bilibili app → scan → confirm");
    ui::note("waiting for scan (timeout 180s)…");

    let cookie = mogu::bilibili::wait_web_qr_login(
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
