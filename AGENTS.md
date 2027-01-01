# AGENTS.md

Prism 是一个 Rust（2024 edition，MSRV `1.100`）编写的社交媒体链接解析与媒体下载库及 CLI（支持 Bilibili、Douyin、Twitter/X、Weibo、微信视频号）。本文档仅记录本仓库的硬约束、架构约定与易踩坑点。

## 目录结构

- `src/main.rs`：CLI 入口（`clap` 子命令、表格/JSON 输出、`indicatif` 进度条，延迟初始化 Tokio 运行时）
- `src/lib.rs`：顶层 `Prism` 门面与公共导出
- `src/json.rs`：零拷贝 SWAR/NEON JSON 扫描器（`Json`、`pick!`、`find_bytes_anchored`、`unescape_str`）
- `src/url.rs`：零正则 URL 提取、候选切分、媒体 URL 快路径校验、HTML 清理与测试辅助
- `src/http.rs`：带连接池缓存的 `api_client`、受限 `download_client`、`follow_redirects`、`read_limited`
- `src/download/mod.rs`：Range 探测、并发分片/单流/小文件下载、原子临时文件重命名、`ffmpeg` 音视频合并
- `src/config.rs`：SQLite `prism.db` 存储与 `mtime+size` 进程内缓存（`PRISM_DB`、`0o600`）
- `src/model.rs` / `src/error.rs` / `src/cookie.rs`：统一数据模型、错误类型与 Cookie 规范化
- `src/auth.rs`：共用扫码登录类型（`QrPayload` / `QrPollStatus`）、轮询等待与登录 CookieJar
- `src/platforms/mod.rs`：`Platform` trait、`impl_platform!` 宏、`PlatformRegistry` 与 `hint()` 域名快速分发
- `src/platforms/<name>/mod.rs`：各平台单文件实现，对外暴露 `pub mod link` / `api` / `parse`（及可选 `login`）；同目录附 `README.md`
- `tests/`：脱机 fixture 解析测试（`*_parse.rs` + `tests/fixtures/`）与 `#[ignore]` 实网测试（`*_live.rs`）

## 开发环境与验证命令

本仓库通过 `flake.nix` + `.envrc`（direnv）提供 Rust 工具链、原生构建依赖与 `ffmpeg-headless`（DASH 合并与下载单测均依赖 `ffmpeg`）。

修改代码后、提交前必须全部通过：

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

- 实网测试默认被 `#[ignore]` 标记，仅在需要且网络可用时手动运行：`cargo test --test <platform>_live -- --ignored`。
- 使用默认 `rustfmt` 配置，不添加 `rustfmt.toml` 来规避格式检查。

## 性能与依赖红线

- **禁止 `unsafe`**：保持全仓纯安全 Rust。
- **解析热路径不回退**：平台解析与链接识别必须继续使用 `src/json.rs`（`Json` / `pick!`）和 `src/url.rs` 的零分配/零正则扫描路径；**不要**重新引入 `regex` 或在平台解析中退回 `serde_json::Value` 全量 DOM 解析。
- **单遍优先**：优先用 `pick!` 合并同一 JSON 对象的多次键查找，避免重复扫描大对象或对每个媒体 URL 回退到 `Url::parse`。
- **保持缓存与启动语义**：不要破坏 `http::api_client` 的客户端复用缓存、`ConfigStore` 基于文件元数据的外部变更失效逻辑，以及 `main.rs` 仅在 `parse`/`download`/`login` 时才启动 Tokio 运行时的延迟初始化。
- **审慎引入依赖**：尽量复用标准库与现有依赖；新增 crate 前先确认无法用少量代码替代，且不要把仅测试使用的特性/依赖放进 `[dependencies]`。

## 安全与兼容性红线

- **防 SSRF 与主机白名单**：
  - 所有页面短链跳转必须限制最大跳数并通过 `is_allowed_page_host` 校验目标主机。
  - 所有媒体 URL 必须升级为 HTTPS 并通过 `is_reviewed_media_host` 白名单校验；下载客户端重定向必须再次校验 `https` 与白名单。
  - API / HTML 响应读取必须经过 `read_limited` 限制字节上限（`MAX_API_BYTES`）。
- **公共 API 与 CLI 契约稳定**：
  - 保持 `prism::*` 及 `prism::platforms::{bilibili,douyin,twitter,weibo}::{link,api,parse}` 的公共导出路径、核心类型、构造器与 `Error` 变体兼容。
  - 保持 CLI 子命令、参数名、短参/别名、`--json`/`--pretty`/`--compact` 输出结构及退出码稳定。
- **本地配置与隐私**：
  - 保持 SQLite `platform_config` 表结构、`PRISM_DB` 环境变量覆盖及 Unix `0o600` 权限兼容。
  - 错误信息与日志必须脱敏（例如网络错误使用 `e.without_url()` 避免泄露带签名的完整 URL），严禁在代码、测试或提交中写入真实 Cookie 或提交 `prism.db`。

## 新增与维护平台规范

1. 每个平台保持单文件 `src/platforms/<name>/mod.rs`，对外导出 `pub mod link`、`pub mod api`、`pub mod parse`（支持扫码登录时另导出 `pub mod login`，共用逻辑放 `src/auth.rs`），使用 `impl_platform!` 宏实现 `Platform` trait，并维护同目录 `README.md`。
2. 新增平台时同步更新以下关联点（易漏）：
   - `src/model.rs`：`PlatformId` 枚举、`ALL`、`as_str()`、`display_name()`。
   - `src/platforms/mod.rs`：`PlatformRegistry::platforms` 固定数组、`hint()` 域名快速分发、`detect()` 与 `match_candidate()`。
   - `src/config.rs`：`Rows` / `read_all` 中与 `PlatformId::ALL.len()` 对齐的定长数组。
3. 必须补齐：
   - 脱机解析测试 `tests/<name>_parse.rs` 及脱敏 fixture（`tests/fixtures/<name>/`），覆盖正常内容、多图/视频/异常错误分支与非白名单域名跳过；
   - 标记 `#[ignore]` 的实网测试 `tests/<name>_live.rs`；
   - 模块内单元测试覆盖链接提取、规范化与主机白名单（可复用 `u::check_links`）。

## 编码风格、测试与 Git 规范

- **语言约定**：用户可见的 CLI 帮助文案、提示与 `Error` 信息使用中文；代码标识符、必要注释与 Git commit message 使用英文。
- **测试底线**：禁止通过删改、跳过或弱化现有测试来迁就实现；修复 Bug 或新增逻辑时同步补充回归测试。
- **提交规范**：使用 Conventional Commits（如 `feat(scope): ...`、`fix: ...`、`perf: ...`、`docs: ...`、`refactor: ...`），英文祈使语气小写标题、不超过 50 字符、不加句号；仅暂存与当前任务明确相关的文件。
- **远端操作**：除非用户明确要求，否则不要执行 `git push` 或修改 Git 历史。
