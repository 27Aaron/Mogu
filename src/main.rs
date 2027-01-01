use std::collections::HashMap;
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use prism::config::{ConfigStore, PlatformConfig, ProxyTarget, load_default_for, normalize_cookie};
use prism::download::{self, Progress as DownloadProgress};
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
    /// 设置平台代理与 Cookie
    #[command(subcommand)]
    Set(SetCommand),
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
        && !"parse p download d dl platforms ls set help"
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
    let parse_p = |raw: &str| {
        PlatformId::parse(raw).ok_or_else(|| {
            let a = PlatformId::ALL.map(PlatformId::as_str).join("、");
            cfg_err(format!(
                "未知平台: {raw}\n可用平台: {a}\n查看全部平台: prism platforms"
            ))
        })
    };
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
