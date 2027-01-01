use std::collections::HashMap;
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use prism::auth::QrPayload;
use prism::config::{ConfigStore, PlatformConfig, ProxyTarget, load_default_for, normalize_cookie};
use prism::download::{self, Progress as DownloadProgress};
use prism::platforms::{bilibili, wechat_channels};
use prism::{DownloadOptions, Error, PlatformId, Prism, Result, platforms::ParseRequest};
use serde_json::json;
use unicode_width::UnicodeWidthStr;

#[derive(Parser)]
#[command(name = "prism", version, about = "Prism — 社交媒体解析与下载工具")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// 解析链接或分享文案
    #[command(alias = "p")]
    Parse(ParseArgs),
    /// 解析并下载媒体
    #[command(alias = "d", alias = "dl")]
    Download(DownloadArgs),
    /// 列出支持的平台
    #[command(alias = "ls")]
    Platforms(OutputArgs),
    /// 扫码登录并保存平台 Cookie
    Login(LoginArgs),
    /// 设置平台代理与 Cookie
    #[command(subcommand)]
    Set(SetCommand),
}

#[derive(Args)]
struct LoginArgs {
    /// 平台 ID（支持 bilibili、wechat_channels）
    #[arg(default_value = "wechat_channels")]
    platform: String,
    /// 登录代理，默认读取平台解析代理
    #[arg(long)]
    proxy: Option<String>,
}

#[derive(Args)]
struct ParseArgs {
    /// 分享链接或包含链接的分享文案
    #[arg(value_name = "INPUT", required = true, num_args = 1..)]
    input: Vec<String>,
    /// 解析代理，默认读取平台解析代理
    #[arg(long)]
    proxy: Option<String>,
    /// 解析 Cookie，默认读取平台 Cookie
    #[arg(long)]
    cookie: Option<String>,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Args, Default, Clone, Copy)]
struct OutputArgs {
    /// 输出 JSON，适合脚本处理
    #[arg(long)]
    json: bool,
    /// 输出格式化 JSON
    #[arg(long, conflicts_with = "compact")]
    pretty: bool,
    /// 输出紧凑 JSON
    #[arg(long, conflicts_with = "pretty")]
    compact: bool,
}
impl OutputArgs {
    fn emit<T: serde::Serialize>(self, v: &T) -> Result<bool> {
        if !(self.json || self.pretty || self.compact) {
            return Ok(false);
        }
        let s = if self.compact {
            serde_json::to_string(v)?
        } else {
            serde_json::to_string_pretty(v)?
        };
        println!("{s}");
        Ok(true)
    }
}

#[derive(Args)]
struct DownloadArgs {
    /// 分享链接或包含链接的分享文案
    #[arg(value_name = "INPUT", required = true, num_args = 1..)]
    input: Vec<String>,
    /// 下载保存目录
    #[arg(short = 'o', long = "output-dir", alias = "path", value_name = "DIR")]
    output_dir: Option<PathBuf>,
    /// 下载代理，默认读取平台下载代理
    #[arg(long, alias = "download-proxy")]
    proxy: Option<String>,
    /// 解析阶段代理，默认读取平台解析代理
    #[arg(long)]
    parse_proxy: Option<String>,
    /// 解析阶段 Cookie，默认读取平台 Cookie
    #[arg(long, alias = "parse-cookie")]
    cookie: Option<String>,
    /// 保存 metadata.json
    #[arg(short = 'm', long = "metadata", alias = "save-metadata")]
    save_metadata: bool,
    /// 不输出状态和进度信息
    #[arg(short = 'q', long)]
    quiet: bool,
    /// 不显示下载进度
    #[arg(long)]
    no_progress: bool,
    /// 单文件分片下载连接数
    #[arg(long, default_value_t = 4)]
    connections: usize,
    /// 多文件并发下载数
    #[arg(long, default_value_t = 4)]
    concurrency: usize,
    #[command(flatten)]
    output: OutputArgs,
}

#[derive(Subcommand)]
enum SetCommand {
    /// 列出平台代理和 Cookie 状态
    List(OutputArgs),
    /// 查看平台配置
    Show {
        platform: String,
        #[command(flatten)]
        output: OutputArgs,
    },
    /// 设置或清除平台代理
    Proxy {
        platform: String,
        proxy: Option<String>,
        /// 代理用途：parse=解析阶段，download=下载阶段，all=两者都设置
        #[arg(long = "for", value_enum, default_value_t = ProxyTargetArg::All)]
        target: ProxyTargetArg,
        /// 清除代理
        #[arg(long)]
        clear: bool,
    },
    /// 设置或清除平台 Cookie
    Cookie {
        platform: String,
        /// 清除 Cookie
        #[arg(long)]
        clear: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ProxyTargetArg {
    Parse,
    Download,
    All,
}

fn cfg_err(m: impl Into<String>) -> Error {
    Error::Config(m.into())
}

fn main() -> ExitCode {
    let mut raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.is_empty() {
        let _ = Cli::command().print_help();
        println!();
        return ExitCode::SUCCESS;
    }
    let first = raw[0].as_str();
    if !first.starts_with('-')
        && !"parse p download d dl platforms ls set login help"
            .split(' ')
            .any(|c| c == first)
    {
        raw.insert(0, "parse".into());
    }
    let cli = match Cli::try_parse_from(std::iter::once("prism".into()).chain(raw)) {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return ExitCode::from(if e.use_stderr() { 2 } else { 0 });
        }
    };
    let res = match cli.command {
        Commands::Platforms(out) => {
            let infos = Prism::new().platforms();
            let d: Vec<_> = infos.iter().map(|i| json!({"id": i.id.as_str(), "name": i.name, "supported_types": i.supported_types})).collect();
            out.emit(&d).map(|ok| {
                if !ok {
                    let rows: Vec<_> = infos
                        .iter()
                        .map(|i| {
                            vec![
                                i.id.as_str().into(),
                                i.name.into(),
                                i.supported_types.join("、"),
                            ]
                        })
                        .collect();
                    print_table(&["平台", "名称", "支持类型"], &rows, false);
                }
            })
        }
        Commands::Set(c) => run_set(c),
        Commands::Login(a) => run_async(run_login(a)),
        Commands::Parse(a) => run_async(async {
            let (p, url, req, _) = resolve_input(&a.input, a.proxy, a.cookie)?;
            let post = p.resolve(url, &req).await?;
            if !a.output.emit(&post)? {
                print_post(&post);
            }
            Ok(())
        }),
        Commands::Download(a) => run_async(run_download(a)),
    };
    if let Err(e) = res {
        for (i, l) in e.to_string().lines().enumerate() {
            eprintln!("{}{l}", if i == 0 { "错误: " } else { "  " });
        }
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

fn run_async<F: std::future::Future<Output = Result<()>>>(fut: F) -> Result<()> {
    let env = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(env)
        .with_writer(std::io::stderr)
        .try_init();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| cfg_err(format!("无法初始化运行时: {e}")))?
        .block_on(fut)
}

type Resolved = (
    Arc<dyn prism::Platform>,
    url::Url,
    ParseRequest,
    PlatformConfig,
);

fn parse_platform_arg(raw: &str) -> Result<PlatformId> {
    PlatformId::parse(raw).ok_or_else(|| {
        let a = PlatformId::ALL.map(PlatformId::as_str).join("、");
        cfg_err(format!(
            "未知平台: {raw}\n可用平台: {a}\n查看全部平台: prism platforms"
        ))
    })
}

async fn run_login(args: LoginArgs) -> Result<()> {
    let id = parse_platform_arg(&args.platform)?;
    let cfg = load_default_for(Some(id))?;
    let proxy = args.proxy.or(cfg.parse_proxy);
    let cookie = match id {
        PlatformId::WechatChannels => {
            eprintln!("正在获取微信扫码登录二维码...");
            let session =
                wechat_channels::login::start_web_qr_login_with_proxy(proxy.as_deref()).await?;
            print_qr_payload(&session.payload(), Some(session.qrcode_url().as_str()));
            eprintln!("请使用微信扫描上方二维码，并在手机上确认登录（约 3 分钟内有效）");
            await_login(wechat_channels::login::wait_web_qr_login(
                &session,
                Duration::from_secs(1),
                Duration::from_secs(180),
            ))
            .await?
        }
        PlatformId::Bilibili => {
            eprintln!("正在获取哔哩哔哩扫码登录二维码...");
            let session = bilibili::login::start_web_qr_login_with_proxy(proxy.as_deref()).await?;
            print_qr_payload(&session.payload(), None);
            eprintln!("请使用哔哩哔哩客户端扫描上方二维码并确认登录（约 3 分钟内有效）");
            await_login(bilibili::login::wait_web_qr_login(
                &session,
                Duration::from_secs(1),
                Duration::from_secs(180),
            ))
            .await?
        }
        _ => {
            return Err(cfg_err(format!(
                "平台 {} 暂不支持扫码登录\n当前支持: bilibili、wechat_channels",
                id.as_str()
            )));
        }
    };
    let store = ConfigStore::open_default()?;
    store.set_cookie(id, &cookie)?;
    println!(
        "已保存 {} Cookie。之后解析或下载该平台内容时会自动使用。",
        id.as_str()
    );
    Ok(())
}

async fn await_login(fut: impl std::future::Future<Output = Result<String>>) -> Result<String> {
    match fut.await {
        Ok(cookie) => Ok(normalize_cookie(&cookie)),
        Err(Error::LoginRequired) => {
            eprintln!("扫码登录未完成（二维码已过期、已取消或登录校验失败），请重新运行。");
            Err(Error::LoginRequired)
        }
        Err(error) => Err(error),
    }
}

fn resolve_input(input: &[String], proxy: Option<String>, ck: Option<String>) -> Result<Resolved> {
    let (p, url) = Prism::new().resolve_url(&input.join(" "))?;
    let cfg = load_default_for(Some(p.id()))?;
    let cookie = ck
        .map(|c| normalize_cookie(&c))
        .filter(|c| !c.is_empty())
        .or_else(|| cfg.cookie.clone());
    let req = ParseRequest {
        proxy: proxy.or_else(|| cfg.parse_proxy.clone()),
        cookie,
    };
    Ok((p, url, req, cfg))
}

async fn run_download(args: DownloadArgs) -> Result<()> {
    let (p, url, req, cfg) = resolve_input(&args.input, args.parse_proxy, args.cookie)?;
    let opts = DownloadOptions {
        output_dir: args.output_dir.unwrap_or_else(|| "downloads".into()),
        proxy: args.proxy.or(cfg.download_proxy),
        connections: args.connections,
        concurrency: args.concurrency,
        save_metadata: args.save_metadata,
    };
    if !args.quiet {
        eprintln!("解析中...");
    }
    let show = !args.quiet && !args.no_progress && std::io::stderr().is_terminal();
    let cli_prog = show.then(|| Arc::new(CliProgress::default()));
    let prog = cli_prog
        .as_ref()
        .map(|x| Arc::clone(x) as Arc<dyn DownloadProgress>);
    let post = p.resolve(url, &req).await?;
    let res = download::download_post(&post, p, &opts, prog).await;
    if let Some(x) = &cli_prog {
        x.finish_all();
    }
    let res = res?;
    if args.output.emit(&res)? {
        return Ok(());
    }
    println!("下载完成: {}", res.output_dir.display());
    if !res.media.is_empty() {
        println!("媒体文件:");
        for f in &res.media {
            println!("  {}", f.path.display());
            if let Some(v) = &f.video_path {
                println!("  {}", v.display());
            }
        }
    }
    Ok(())
}

fn run_set(command: SetCommand) -> Result<()> {
    let store = ConfigStore::open_default()?;
    let cj = |p: PlatformId, c: &PlatformConfig| json!({"id": p.as_str(), "name": p.display_name(), "parse_proxy": c.parse_proxy, "download_proxy": c.download_proxy, "cookie": c.cookie.is_some()});
    let parse_p = parse_platform_arg;
    match command {
        SetCommand::List(out) => {
            let rows = store.rows(&PlatformId::ALL)?;
            let d: Vec<_> = rows.iter().map(|(id, c)| cj(*id, c)).collect();
            if !out.emit(&d)? {
                let m = |on: bool| if on { "✓" } else { "✗" }.into();
                let tbl: Vec<_> = rows
                    .iter()
                    .map(|(p, c)| {
                        vec![
                            p.as_str().into(),
                            p.display_name().into(),
                            m(c.parse_proxy.is_some()),
                            m(c.download_proxy.is_some()),
                            m(c.cookie.is_some()),
                        ]
                    })
                    .collect();
                print_table(
                    &["平台", "名称", "解析代理", "下载代理", "Cookie"],
                    &tbl,
                    true,
                );
            }
        }
        SetCommand::Show { platform, output } => {
            let p = parse_p(&platform)?;
            let c = store.get(p)?;
            if !output.emit(&cj(p, &c))? {
                let (pp, dp) = (
                    c.parse_proxy.as_deref().unwrap_or("未设置"),
                    c.download_proxy.as_deref().unwrap_or("未设置"),
                );
                let ck = c.cookie.as_ref().map_or("未保存", |_| "已保存");
                println!(
                    "平台: {}\n名称: {}\n解析代理: {pp}\n下载代理: {dp}\nCookie: {ck}",
                    p.as_str(),
                    p.display_name()
                );
            }
        }
        SetCommand::Proxy {
            platform,
            proxy,
            target,
            clear,
        } => {
            let p = parse_p(&platform)?;
            let (t, lbl) = match target {
                ProxyTargetArg::Parse => (ProxyTarget::Parse, "解析代理"),
                ProxyTargetArg::Download => (ProxyTarget::Download, "下载代理"),
                ProxyTargetArg::All => (ProxyTarget::All, "解析代理和下载代理"),
            };
            if clear {
                if proxy.is_some() {
                    return Err(cfg_err(
                        "清除代理时不需要填写代理地址。\n示例: prism set proxy weibo --clear",
                    ));
                }
                if store.clear_proxy(p, t)? {
                    println!("已清除 {} 的{lbl}。", p.as_str());
                } else {
                    println!("{} 还没有配置{lbl}，无需清除。", p.as_str());
                }
                return Ok(());
            }
            let px = proxy
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| {
                    cfg_err("缺少代理地址。\n示例: prism set proxy weibo http://127.0.0.1:7890")
                })?;
            store.set_proxy(p, px, t)?;
            println!("已设置 {} 的{lbl}。\n代理地址: {px}", p.as_str());
        }
        SetCommand::Cookie { platform, clear } => {
            let p = parse_p(&platform)?;
            if clear {
                if store.clear_cookie(p)? {
                    println!("已清除 {} Cookie。", p.as_str());
                } else {
                    println!("{} 还没有保存 Cookie，无需清除。", p.as_str());
                }
                return Ok(());
            }
            let raw = if std::io::stdin().is_terminal() {
                rpassword::prompt_password(format!(
                    "请输入 {} Cookie（输入不会回显）: ",
                    p.as_str()
                ))
            } else {
                let mut b = String::new();
                std::io::stdin().read_to_string(&mut b).map(|_| b)
            }
            .map_err(|e| cfg_err(format!("读取 Cookie 失败: {e}")))?;
            let ck = normalize_cookie(&raw);
            if ck.is_empty() {
                return Err(cfg_err("Cookie 不能为空"));
            }
            store.set_cookie(p, &ck)?;
            println!(
                "已保存 {} Cookie。之后解析或下载该平台内容时会自动使用。",
                p.as_str()
            );
        }
    }
    Ok(())
}

fn print_table(headers: &[&str], rows: &[Vec<String>], pad_last: bool) {
    let w: Vec<_> = (0..headers.len())
        .map(|i| {
            rows.iter()
                .map(|r| r[i].width())
                .chain([headers[i].width()])
                .max()
                .unwrap_or(4)
        })
        .collect();
    let line = |it: &mut dyn Iterator<Item = &str>| {
        for (i, v) in it.enumerate() {
            let pad = if pad_last || i + 1 < w.len() {
                w[i].saturating_sub(v.width())
            } else {
                0
            };
            print!("{}{v}{}", if i > 0 { "  " } else { "" }, " ".repeat(pad));
        }
        println!();
    };
    line(&mut headers.iter().copied());
    let sep: Vec<_> = (0..w.len())
        .map(|i| {
            "-".repeat(if !pad_last && i + 1 == w.len() {
                headers[i].width()
            } else {
                w[i]
            })
        })
        .collect();
    line(&mut sep.iter().map(String::as_str));
    rows.iter()
        .for_each(|r| line(&mut r.iter().map(String::as_str)));
}

fn print_post(post: &prism::Post) {
    println!(
        "平台: {} ({})\n类型: {}",
        post.platform.as_str(),
        post.platform.display_name(),
        post.kind.as_str()
    );
    for (k, v) in [("标题", &post.title), ("正文", &post.content)] {
        if !v.is_empty() {
            println!("{k}: {v}");
        }
    }
    if let Some(a) = &post.author {
        println!("作者: {a}");
    }
    println!("原链接: {}\n媒体: {} 个", post.raw_url, post.media.len());
    for (i, m) in post.media.iter().enumerate() {
        let mut ex = Vec::new();
        if m.width > 0 && m.height > 0 {
            ex.push(format!("{}x{}", m.width, m.height));
        }
        if let Some(d) = m.duration {
            ex.push(format!("{d:.1}s"));
        }
        if m.video_url.is_some() {
            ex.push("含视频".into());
        }
        let sfx = if ex.is_empty() {
            String::new()
        } else {
            format!(" ({})", ex.join(", "))
        };
        println!("  {}. [{}] {}{sfx}", i + 1, m.kind.as_str(), m.url);
        if let Some(t) = &m.thumb_url {
            println!("     缩略图: {t}");
        }
    }
}

#[derive(Default)]
struct CliProgress {
    multi: MultiProgress,
    bars: Mutex<HashMap<usize, ProgressBar>>,
}
impl CliProgress {
    fn finish_all(&self) {
        if let Ok(mut b) = self.bars.lock() {
            b.drain().for_each(|(_, bar)| bar.finish_and_clear());
        }
    }
}
impl DownloadProgress for CliProgress {
    fn on_file_start(&self, i: usize, total: usize, label: &str, bytes: Option<u64>) {
        let bar = ProgressBar::new(bytes.unwrap_or(0));
        if let Ok(s) = ProgressStyle::with_template("{prefix:.bold} {spinner:.cyan} {bytes} {msg}")
        {
            bar.set_style(s);
        }
        bar.set_prefix(format!("[{}/{}]", i + 1, total));
        bar.set_message(label.to_owned());
        if let Ok(mut b) = self.bars.lock() {
            b.insert(i, self.multi.add(bar));
        }
    }
    fn on_bytes(&self, i: usize, dl: u64, total: Option<u64>) {
        let Some(bar) = self.bars.lock().ok().and_then(|b| b.get(&i).cloned()) else {
            return;
        };
        if let Some(t) = total
            && bar.length() != Some(t)
        {
            let tpl = "{prefix:.bold} {bar:24.cyan/blue} {bytes}/{total_bytes} ({percent}%) {msg}";
            if bar.length().is_none_or(|c| c == 0)
                && let Ok(s) = ProgressStyle::with_template(tpl)
            {
                bar.set_style(s.progress_chars("█░"));
            }
            bar.set_length(t);
        }
        bar.set_position(dl);
    }
    fn on_file_finish(&self, i: usize) {
        if let Ok(mut b) = self.bars.lock()
            && let Some(bar) = b.remove(&i)
        {
            bar.finish_and_clear();
        }
    }
}

fn print_qr_payload(payload: &QrPayload, fallback_url: Option<&str>) {
    let rendered = match payload {
        QrPayload::Url(url) => render_terminal_qr(url),
        QrPayload::Jpeg(bytes) => render_terminal_qr_jpeg(bytes),
    };
    match rendered {
        Some(art) => {
            println!();
            if std::io::stdout().is_terminal() {
                let colored = art
                    .lines()
                    .map(|line| format!("\x1b[30;47m{line}\x1b[0m"))
                    .collect::<Vec<_>>()
                    .join("\n");
                println!("{colored}");
            } else {
                println!("{art}");
            }
            println!();
        }
        None => {
            let url = fallback_url.or(match payload {
                QrPayload::Url(url) => Some(url.as_str()),
                _ => None,
            });
            if let Some(url) = url {
                eprintln!("终端二维码渲染失败，可尝试手动打开以下地址: {url}");
            } else {
                eprintln!("终端二维码渲染失败，请重新运行登录命令。");
            }
        }
    }
}

fn render_terminal_qr(url: &str) -> Option<String> {
    use qrcode::QrCode;
    use qrcode::render::unicode::Dense1x2;

    let code = QrCode::new(url.as_bytes()).ok()?;
    Some(
        code.render::<Dense1x2>()
            .dark_color(Dense1x2::Dark)
            .light_color(Dense1x2::Light)
            .build(),
    )
}

fn render_terminal_qr_jpeg(image: &[u8]) -> Option<String> {
    use jpeg_decoder::{Decoder, PixelFormat};
    use std::io::Cursor;

    const MAX_QR_IMAGE_DIMENSION: usize = 4096;

    let mut decoder = Decoder::new(Cursor::new(image));
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    let width = usize::from(info.width);
    let height = usize::from(info.height);
    if width == 0
        || height == 0
        || width > MAX_QR_IMAGE_DIMENSION
        || height > MAX_QR_IMAGE_DIMENSION
    {
        return None;
    }
    let mut pixels = decoder.decode().ok()?;
    let luma = match info.pixel_format {
        PixelFormat::L8 => pixels,
        PixelFormat::RGB24 => {
            let pixel_count = width.checked_mul(height)?;
            if pixels.len() != pixel_count.checked_mul(3)? {
                return None;
            }
            for index in 0..pixel_count {
                let offset = index * 3;
                let value = u32::from(pixels[offset]) * 299
                    + u32::from(pixels[offset + 1]) * 587
                    + u32::from(pixels[offset + 2]) * 114;
                pixels[index] = u8::try_from(value / 1000).ok()?;
            }
            pixels.truncate(pixel_count);
            pixels
        }
        _ => return None,
    };
    render_terminal_qr_luma(&luma, width, height)
}

fn render_terminal_qr_luma(pixels: &[u8], width: usize, height: usize) -> Option<String> {
    const DARK_THRESHOLD: u8 = 128;

    if width == 0 || width != height || pixels.len() != width.checked_mul(height)? {
        return None;
    }

    let mut min_x = width;
    let mut min_y = height;
    for (index, value) in pixels.iter().enumerate() {
        if *value < DARK_THRESHOLD {
            min_x = min_x.min(index % width);
            min_y = min_y.min(index / width);
        }
    }
    if min_x == width || min_y == height {
        return None;
    }

    let row = &pixels[min_y * width..(min_y + 1) * width];
    let mut runs = Vec::new();
    let mut current_dark = row[0] < DARK_THRESHOLD;
    let mut current_len = 1usize;
    for value in &row[1..] {
        let dark = *value < DARK_THRESHOLD;
        if dark == current_dark {
            current_len += 1;
        } else {
            runs.push(current_len);
            current_dark = dark;
            current_len = 1;
        }
    }
    runs.push(current_len);

    let module_size = runs
        .into_iter()
        .filter(|length| *length >= 2)
        .reduce(gcd)
        .filter(|size| *size >= 2 && width.is_multiple_of(*size))?;
    let modules = width / module_size;
    let quiet_modules = (min_x / module_size).min(min_y / module_size);
    let code_modules = modules.checked_sub(quiet_modules.checked_mul(2)?)?;
    if !(21..=177).contains(&code_modules) || (code_modules - 21) % 4 != 0 {
        return None;
    }

    let matrix_len = modules.checked_mul(modules)?;
    let mut matrix = vec![false; matrix_len];
    let cell_area = module_size.checked_mul(module_size)?;
    for cell_y in 0..modules {
        for cell_x in 0..modules {
            let mut dark_pixels = 0usize;
            for y in cell_y * module_size..(cell_y + 1) * module_size {
                for x in cell_x * module_size..(cell_x + 1) * module_size {
                    dark_pixels += usize::from(pixels[y * width + x] < DARK_THRESHOLD);
                }
            }
            matrix[cell_y * modules + cell_x] = dark_pixels * 2 >= cell_area;
        }
    }

    let mut art = String::with_capacity(matrix_len.saturating_mul(3).saturating_add(modules / 2));
    for y in (0..modules).step_by(2) {
        for x in 0..modules {
            let top = matrix[y * modules + x];
            let bottom = y + 1 < modules && matrix[(y + 1) * modules + x];
            art.push(match (top, bottom) {
                (false, false) => ' ',
                (true, false) => '▀',
                (false, true) => '▄',
                (true, true) => '█',
            });
        }
        if y + 2 < modules {
            art.push('\n');
        }
    }
    Some(art)
}

fn gcd(mut left: usize, mut right: usize) -> usize {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left
}

#[cfg(test)]
mod qr_tests {
    use super::*;

    #[test]
    fn renders_sampled_qr_grid() {
        let module_size = 2;
        let modules = 47;
        let width = module_size * modules;
        let mut pixels = vec![255; width * width];
        for module_y in 3..44 {
            for module_x in 3..44 {
                for y in module_y * module_size..(module_y + 1) * module_size {
                    for x in module_x * module_size..(module_x + 1) * module_size {
                        pixels[y * width + x] = 0;
                    }
                }
            }
        }

        let art = render_terminal_qr_luma(&pixels, width, width).unwrap();
        assert_eq!(art.lines().count(), 24);
        assert!(art.contains('█'));
    }

    #[test]
    fn rejects_non_qr_grid_dimensions() {
        let pixels = vec![0; 40 * 40];
        assert!(render_terminal_qr_luma(&pixels, 40, 40).is_none());
    }

    #[test]
    fn renders_url_qr() {
        let art = render_terminal_qr(
            "https://passport.bilibili.com/h5-app/passport/login/scan?qrcode_key=abc",
        )
        .unwrap();
        assert!(art.lines().count() > 10);
        assert!(art.contains('█') || art.contains('▀') || art.contains('▄'));
    }
}
