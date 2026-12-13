//! CLI subcommand implementations.

mod download;
mod health;
mod qr;

pub use download::{download, resolve};
pub use health::{
    bilibili_login, bilibili_logout, bilibili_status, doctor, platforms, wechat_login,
    wechat_logout, wechat_status,
};
