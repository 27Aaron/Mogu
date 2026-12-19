//! CLI subcommand implementations.

mod download;
mod health;
mod qr;
mod qr_bridge;

pub use download::{DownloadCmdOptions, ResolveCmdOptions, download, resolve};
pub use health::{
    auth_login, auth_logout, auth_set, auth_status, bilibili_login, bilibili_logout,
    bilibili_status, clean_url, completions, doctor, platforms, set_lang, set_list, set_proxy,
    set_show, weixin_login, weixin_logout, weixin_status,
};
