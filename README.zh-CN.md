# Mogu

[English](./README.md) | **简体中文**

Mogu 核心媒体下载基础设施。平台适配层将在后续重构中加入，目前故意留空。

## 核心模块

- `media::downloader` — 安全 HTTP(S) 媒体下载器（仅 HTTPS、SSRF 白名单、流式写入、续传、分段、解密钩子）。
- `media::ytdlp` — 沙箱化的 `yt-dlp` 外部工具适配。
- `media::bmff` — MP4/BMFF 文件头校验。
- `model` — 通用媒体来源与帖子数据类型。
- `error` / `i18n` — 类型化错误与 `en` / `zh-CN` 语言文案。

## CLI

```bash
mogu --lang zh-CN set lang zh-CN   # 保存显示语言
mogu set lang                       # 查看当前语言
mogu set lang --clear               # 清除已保存语言
mogu doctor                         # 检查外部工具
mogu completions zsh                # 生成 shell 补全
```

运行时环境变量（当前目录存在 `.env` 时也会按白名单加载，示例见 [.env.example](./.env.example)）：

- `MOGU_DB` — SQLite 状态数据库路径（默认 `./mogu.db`）
- `MOGU_LANG` — 显示语言（`en`、`zh-CN`）
- `MOGU_FFPROBE` — `ffprobe` 可执行文件路径
- `MOGU_YTDLP` — `yt-dlp` 可执行文件路径

## 开发

```bash
nix develop
just check
cargo test --locked <name>
```

## 许可证

[MIT](./LICENSE)
