use std::{
    collections::HashMap,
    io::{IsTerminal, Read},
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, Mutex},
};

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use prism::{
    DownloadOptions, MediaKind, PlatformId, PostKind, Prism,
    config::{ConfigStore, PlatformConfig, ProxyTarget, normalize_cookie},
    download::{DownloadedFile, Progress as DownloadProgress},
    platforms::ParseRequest,
};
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
    fn mode(self) -> (bool, bool) {
        let json = self.json || self.pretty || self.compact;
        let pretty = !self.compact;
        (json, pretty)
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

impl From<ProxyTargetArg> for ProxyTarget {
    fn from(value: ProxyTargetArg) -> Self {
        match value {
            ProxyTargetArg::Parse => Self::Parse,
            ProxyTargetArg::Download => Self::Download,
            ProxyTargetArg::All => Self::All,
        }
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.is_empty() {
        let mut command = Cli::command();
        let _ = command.print_help();
        println!();
        return ExitCode::SUCCESS;
    }

    let normalized = normalize_args(raw);
    let cli = match Cli::try_parse_from(std::iter::once("prism".to_owned()).chain(normalized)) {
        Ok(cli) => cli,
        Err(error) => {
            let code = if error.use_stderr() { 2 } else { 0 };
            let _ = error.print();
            return ExitCode::from(code);
        }
    };

    init_tracing();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("错误: 无法初始化运行时: {error}");
            return ExitCode::from(1);
        }
    };

    match runtime.block_on(run(cli)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            print_error(&error);
            ExitCode::from(1)
        }
    }
}

fn normalize_args(mut args: Vec<String>) -> Vec<String> {
    let first = args.first().map(String::as_str).unwrap_or_default();
    let is_command = matches!(
        first,
        "parse" | "p" | "download" | "d" | "dl" | "platforms" | "ls" | "set" | "help"
    );
    if !is_command && !first.starts_with('-') {
        args.insert(0, "parse".to_owned());
    }
    args
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}

async fn run(cli: Cli) -> prism::Result<()> {
    match cli.command {
        Commands::Parse(args) => run_parse(args).await,
        Commands::Download(args) => run_download(args).await,
        Commands::Platforms(output) => run_platforms(output),
        Commands::Set(command) => run_set(command),
    }
}

async fn run_parse(args: ParseArgs) -> prism::Result<()> {
    let input = args.input.join(" ");
    let prism = Prism::new();
    let platform_id = prism.detect_platform(&input);
    let config = load_config(platform_id)?;
    let proxy = args.proxy.or(config.parse_proxy);
    let cookie = args
        .cookie
        .map(|cookie| normalize_cookie(&cookie))
        .filter(|cookie| !cookie.is_empty())
        .or(config.cookie);

    let post = prism.parse(&input, &ParseRequest { proxy, cookie }).await?;

    let (json_output, pretty) = args.output.mode();
    if json_output {
        print_json(&post, pretty)
    } else {
        print_post_summary(&post);
        Ok(())
    }
}

async fn run_download(args: DownloadArgs) -> prism::Result<()> {
    let input = args.input.join(" ");
    let prism = Prism::new();
    let platform_id = prism.detect_platform(&input);
    let config = load_config(platform_id)?;
    let parse_proxy = args.parse_proxy.or(config.parse_proxy);
    let download_proxy = args.proxy.or(config.download_proxy);
    let cookie = args
        .cookie
        .map(|cookie| normalize_cookie(&cookie))
        .filter(|cookie| !cookie.is_empty())
        .or(config.cookie);

    let options = DownloadOptions {
        output_dir: args
            .output_dir
            .unwrap_or_else(|| PathBuf::from("downloads")),
        proxy: download_proxy,
        connections: args.connections,
        concurrency: args.concurrency,
        save_metadata: args.save_metadata,
    };

    let show_progress = !args.quiet && !args.no_progress && std::io::stderr().is_terminal();
    if !args.quiet {
        eprintln!("解析中...");
    }
    let cli_progress = show_progress.then(|| Arc::new(CliProgress::new()));
    let progress: Option<Arc<dyn DownloadProgress>> = cli_progress
        .as_ref()
        .map(|progress| Arc::clone(progress) as Arc<dyn DownloadProgress>);

    let result = prism
        .download(
            &input,
            &ParseRequest {
                proxy: parse_proxy,
                cookie,
            },
            &options,
            progress,
        )
        .await;

    if let Some(progress) = &cli_progress {
        progress.finish_all();
    }
    let result = result?;

    let (json_output, pretty) = args.output.mode();
    if json_output {
        print_json(&result, pretty)
    } else {
        print_download_summary(&result);
        Ok(())
    }
}

fn run_platforms(output: OutputArgs) -> prism::Result<()> {
    let prism = Prism::new();
    let infos = prism.platforms();
    let (json_output, pretty) = output.mode();
    if json_output {
        let data: Vec<_> = infos
            .iter()
            .map(|info| {
                json!({
                    "id": info.id.as_str(),
                    "name": info.name,
                    "supported_types": info.supported_types,
                })
            })
            .collect();
        return print_json(&data, pretty);
    }

    let rows: Vec<(String, String, String)> = infos
        .iter()
        .map(|info| {
            (
                info.id.as_str().to_owned(),
                info.name.to_owned(),
                info.supported_types.join("、"),
            )
        })
        .collect();
    let id_width = rows
        .iter()
        .map(|row| display_width(&row.0))
        .chain([display_width("平台")])
        .max()
        .unwrap_or(4);
    let name_width = rows
        .iter()
        .map(|row| display_width(&row.1))
        .chain([display_width("名称")])
        .max()
        .unwrap_or(4);

    println!(
        "{}  {}  支持类型",
        pad_display("平台", id_width),
        pad_display("名称", name_width)
    );
    println!(
        "{}  {}  --------",
        pad_display(&"-".repeat(id_width), id_width),
        pad_display(&"-".repeat(name_width), name_width)
    );
    for (platform_id, name, supported_types) in rows {
        println!(
            "{}  {}  {}",
            pad_display(&platform_id, id_width),
            pad_display(&name, name_width),
            supported_types
        );
    }
    Ok(())
}

fn run_set(command: SetCommand) -> prism::Result<()> {
    let store = ConfigStore::open_default()?;
    match command {
        SetCommand::List(output) => {
            let rows = store.rows(&PlatformId::ALL)?;
            let (json_output, pretty) = output.mode();
            if json_output {
                let data: Vec<_> = rows
                    .iter()
                    .map(|(id, config)| platform_config_json(*id, config))
                    .collect();
                return print_json(&data, pretty);
            }
            print_config_table(&rows);
            Ok(())
        }
        SetCommand::Show { platform, output } => {
            let platform = parse_platform(&platform)?;
            let config = store.get(platform)?;
            let (json_output, pretty) = output.mode();
            if json_output {
                return print_json(&platform_config_json(platform, &config), pretty);
            }
            println!("平台: {}", platform.as_str());
            println!("名称: {}", platform.display_name());
            println!(
                "解析代理: {}",
                config.parse_proxy.as_deref().unwrap_or("未设置")
            );
            println!(
                "下载代理: {}",
                config.download_proxy.as_deref().unwrap_or("未设置")
            );
            println!(
                "Cookie: {}",
                if config.cookie.is_some() {
                    "已保存"
                } else {
                    "未保存"
                }
            );
            Ok(())
        }
        SetCommand::Proxy {
            platform,
            proxy,
            target,
            clear,
        } => {
            let platform = parse_platform(&platform)?;
            let target: ProxyTarget = target.into();
            if clear {
                if proxy.is_some() {
                    return Err(prism::Error::Config(
                        "清除代理时不需要填写代理地址。\n示例: prism set proxy weibo --clear"
                            .into(),
                    ));
                }
                let changed = store.clear_proxy(platform, target)?;
                if changed {
                    println!(
                        "已清除 {} 的{}。",
                        platform.as_str(),
                        proxy_target_label(target)
                    );
                } else {
                    println!(
                        "{} 还没有配置{}，无需清除。",
                        platform.as_str(),
                        proxy_target_label(target)
                    );
                }
                return Ok(());
            }
            let Some(proxy) = proxy.filter(|value| !value.trim().is_empty()) else {
                return Err(prism::Error::Config(
                    "缺少代理地址。\n示例: prism set proxy weibo http://127.0.0.1:7890".into(),
                ));
            };
            store.set_proxy(platform, proxy.trim(), target)?;
            println!(
                "已设置 {} 的{}。",
                platform.as_str(),
                proxy_target_label(target)
            );
            println!("代理地址: {}", proxy.trim());
            Ok(())
        }
        SetCommand::Cookie { platform, clear } => {
            let platform = parse_platform(&platform)?;
            if clear {
                if store.clear_cookie(platform)? {
                    println!("已清除 {} Cookie。", platform.as_str());
                } else {
                    println!("{} 还没有保存 Cookie，无需清除。", platform.as_str());
                }
                return Ok(());
            }
            let raw = if std::io::stdin().is_terminal() {
                rpassword::prompt_password(format!(
                    "请输入 {} Cookie（输入不会回显）: ",
                    platform.as_str()
                ))
                .map_err(|error| prism::Error::Config(format!("读取 Cookie 失败: {error}")))?
            } else {
                let mut buffer = String::new();
                std::io::stdin()
                    .read_to_string(&mut buffer)
                    .map_err(|error| prism::Error::Config(format!("读取 Cookie 失败: {error}")))?;
                buffer
            };
            let cookie = normalize_cookie(&raw);
            if cookie.is_empty() {
                return Err(prism::Error::Config("Cookie 不能为空".into()));
            }
            store.set_cookie(platform, &cookie)?;
            println!(
                "已保存 {} Cookie。之后解析或下载该平台内容时会自动使用。",
                platform.as_str()
            );
            Ok(())
        }
    }
}

fn load_config(platform: Option<PlatformId>) -> prism::Result<PlatformConfig> {
    let Some(platform) = platform else {
        return Ok(PlatformConfig::default());
    };
    ConfigStore::open_default()?.get(platform)
}

fn parse_platform(raw: &str) -> prism::Result<PlatformId> {
    PlatformId::parse(raw).ok_or_else(|| {
        let available = PlatformId::ALL
            .iter()
            .map(|platform| platform.as_str())
            .collect::<Vec<_>>()
            .join("、");
        prism::Error::Config(format!(
            "未知平台: {raw}\n可用平台: {available}\n查看全部平台: prism platforms"
        ))
    })
}

fn platform_config_json(platform: PlatformId, config: &PlatformConfig) -> serde_json::Value {
    json!({
        "id": platform.as_str(),
        "name": platform.display_name(),
        "parse_proxy": config.parse_proxy,
        "download_proxy": config.download_proxy,
        "cookie": config.cookie.is_some(),
    })
}

fn print_config_table(rows: &[(PlatformId, PlatformConfig)]) {
    let table: Vec<(String, String, String, String, String)> = rows
        .iter()
        .map(|(platform, config)| {
            (
                platform.as_str().to_owned(),
                platform.display_name().to_owned(),
                status_text(config.parse_proxy.is_some()),
                status_text(config.download_proxy.is_some()),
                status_text(config.cookie.is_some()),
            )
        })
        .collect();
    let widths = [
        table
            .iter()
            .map(|row| display_width(&row.0))
            .chain([display_width("平台")])
            .max()
            .unwrap_or(4),
        table
            .iter()
            .map(|row| display_width(&row.1))
            .chain([display_width("名称")])
            .max()
            .unwrap_or(4),
        display_width("解析代理"),
        display_width("下载代理"),
        display_width("Cookie"),
    ];
    println!(
        "{}  {}  {}  {}  {}",
        pad_display("平台", widths[0]),
        pad_display("名称", widths[1]),
        pad_display("解析代理", widths[2]),
        pad_display("下载代理", widths[3]),
        pad_display("Cookie", widths[4])
    );
    println!(
        "{}  {}  {}  {}  {}",
        pad_display(&"-".repeat(widths[0]), widths[0]),
        pad_display(&"-".repeat(widths[1]), widths[1]),
        pad_display("--------", widths[2]),
        pad_display("--------", widths[3]),
        pad_display("------", widths[4])
    );
    for row in table {
        println!(
            "{}  {}  {}  {}  {}",
            pad_display(&row.0, widths[0]),
            pad_display(&row.1, widths[1]),
            pad_display(&row.2, widths[2]),
            pad_display(&row.3, widths[3]),
            pad_display(&row.4, widths[4])
        );
    }
}

fn print_post_summary(post: &prism::Post) {
    println!(
        "平台: {} ({})",
        post.platform.as_str(),
        post.platform.display_name()
    );
    println!("类型: {}", post_kind_label(post.kind));
    if !post.title.is_empty() {
        println!("标题: {}", post.title);
    }
    if !post.content.is_empty() {
        println!("正文: {}", post.content);
    }
    if let Some(author) = &post.author {
        println!("作者: {author}");
    }
    println!("原链接: {}", post.raw_url);
    if post.media.is_empty() {
        println!("媒体: 0 个");
        return;
    }
    println!("媒体: {} 个", post.media.len());
    for (index, item) in post.media.iter().enumerate() {
        let mut extra = Vec::new();
        if item.width > 0 && item.height > 0 {
            extra.push(format!("{}x{}", item.width, item.height));
        }
        if let Some(duration) = item.duration {
            extra.push(format!("{duration:.1}s"));
        }
        if item.video_url.is_some() {
            extra.push("含视频".into());
        }
        let suffix = if extra.is_empty() {
            String::new()
        } else {
            format!(" ({})", extra.join(", "))
        };
        println!(
            "  {}. [{}] {}{}",
            index + 1,
            media_kind_label(item.kind),
            item.url,
            suffix
        );
        if let Some(thumb) = &item.thumb_url {
            println!("     缩略图: {thumb}");
        }
    }
}

fn print_download_summary(result: &prism::DownloadResult) {
    println!("下载完成: {}", result.output_dir.display());
    if result.media.is_empty() {
        return;
    }
    println!("媒体文件:");
    for file in &result.media {
        print_downloaded_file(file);
    }
}

fn print_downloaded_file(file: &DownloadedFile) {
    println!("  {}", file.path.display());
    if let Some(video_path) = &file.video_path {
        println!("  {}", video_path.display());
    }
}

fn print_json<T: serde::Serialize>(value: &T, pretty: bool) -> prism::Result<()> {
    let text = if pretty {
        serde_json::to_string_pretty(value)?
    } else {
        serde_json::to_string(value)?
    };
    println!("{text}");
    Ok(())
}

fn post_kind_label(kind: PostKind) -> &'static str {
    match kind {
        PostKind::Text => "text",
        PostKind::Image => "image",
        PostKind::Video => "video",
        PostKind::Mixed => "multimedia",
        PostKind::Music => "music",
    }
}

fn media_kind_label(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "image",
        MediaKind::Video => "video",
        MediaKind::Gif => "gif",
        MediaKind::LivePhoto => "live_photo",
        MediaKind::Audio => "audio",
    }
}

fn proxy_target_label(target: ProxyTarget) -> &'static str {
    match target {
        ProxyTarget::Parse => "解析代理",
        ProxyTarget::Download => "下载代理",
        ProxyTarget::All => "解析代理和下载代理",
    }
}

fn status_text(enabled: bool) -> String {
    if enabled { "✓".into() } else { "✗".into() }
}

fn display_width(value: &str) -> usize {
    UnicodeWidthStr::width(value)
}

fn pad_display(value: &str, width: usize) -> String {
    let padding = width.saturating_sub(display_width(value));
    format!("{value}{}", " ".repeat(padding))
}

fn print_error(error: &prism::Error) {
    let text = error.to_string();
    let mut lines = text.lines();
    if let Some(first) = lines.next() {
        eprintln!("错误: {first}");
    }
    for line in lines {
        eprintln!("  {line}");
    }
}

struct CliProgress {
    multi: MultiProgress,
    bars: Mutex<HashMap<usize, ProgressBar>>,
}

impl CliProgress {
    fn new() -> Self {
        Self {
            multi: MultiProgress::new(),
            bars: Mutex::new(HashMap::new()),
        }
    }

    fn finish_all(&self) {
        if let Ok(mut bars) = self.bars.lock() {
            for (_, bar) in bars.drain() {
                bar.finish_and_clear();
            }
        }
    }
}

impl DownloadProgress for CliProgress {
    fn on_file_start(&self, index: usize, total: usize, label: &str, total_bytes: Option<u64>) {
        let bar = ProgressBar::new(total_bytes.unwrap_or(0));
        if let Ok(style) =
            ProgressStyle::with_template("{prefix:.bold} {spinner:.cyan} {bytes} {msg}")
        {
            bar.set_style(style);
        }
        bar.set_prefix(format!("[{}/{}]", index + 1, total));
        bar.set_message(label.to_owned());
        let bar = self.multi.add(bar);
        if let Ok(mut bars) = self.bars.lock() {
            bars.insert(index, bar);
        }
    }

    fn on_bytes(&self, index: usize, downloaded: u64, total_bytes: Option<u64>) {
        let bar = self
            .bars
            .lock()
            .ok()
            .and_then(|bars| bars.get(&index).cloned());
        let Some(bar) = bar else {
            return;
        };
        if let Some(total) = total_bytes
            && bar.length() != Some(total)
        {
            if bar.length().is_none_or(|current| current == 0)
                && let Ok(style) = ProgressStyle::with_template(
                    "{prefix:.bold} {bar:24.cyan/blue} {bytes}/{total_bytes} ({percent}%) {msg}",
                )
            {
                bar.set_style(style.progress_chars("█░"));
            }
            bar.set_length(total);
        }
        bar.set_position(downloaded);
    }

    fn on_file_finish(&self, index: usize) {
        if let Ok(mut bars) = self.bars.lock()
            && let Some(bar) = bars.remove(&index)
        {
            bar.finish_and_clear();
        }
    }
}
