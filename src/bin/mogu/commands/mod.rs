//! CLI subcommand implementations.

mod download;
mod health;
mod qr;

pub use download::{download, resolve};
pub use health::{
    bilibili_login, bilibili_logout, bilibili_status, doctor, platforms, weixin_login,
    weixin_logout, weixin_status,
};
