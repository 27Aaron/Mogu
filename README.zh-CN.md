# Mogu

[English](./README.md) | **简体中文**

用于解析社交媒体分享链接并下载对应媒体的 Rust 函数库与命令行工具（`mogu`）。

## 功能

- 解析各平台分享文本或标准链接。
- 通过统一的安全下载器下载视频、图片集与文章图片。
- 将文章正文保存为 Markdown，并把图片链接改写为本地文件。
- 输出结构化 JSON，便于脚本与管线处理。
- 登录凭证、代理与语言设置统一保存在权限受限的 SQLite 数据库（`./mogu.db`，可用 `MOGU_DB` 覆盖）。

## 支持的平台

| 平台 | ID | 内容 | 说明 |
| --- | --- | --- | --- |
| 哔哩哔哩 | `bilibili` | 视频 / 动态 / 音频 / 国际版 | 二维码登录可解锁更高清 |
| 抖音 | `douyin` | 视频 / 图片集 / 实况照片 | 签名移动端 API + 网页回退 |
| X (Twitter) | `twitter` | 推文 / 视频 / GIF / X 长文 | GraphQL API；可选 `TWITTER_COOKIE` |
| 微博 | `weibo` | 视频 / 图片集 / 实况照片 / GIF / 纯文本 | 公开 API，匿名访问 |
| 微信视频号 | `weixin_channels` | 视频 | 需要 `YUANBAO_COOKIE`（二维码登录） |

对于富文本帖子（例如 X 长文），`mogu download` 还会把正文保存为 Markdown（`<Platform>_<post_id>.md`），并把图片链接改写为已下载的本地文件。`mogu resolve --json` 会内嵌返回 Markdown 正文。

## 环境需求

- Nix（推荐）或 Rust 1.99.1+
- 媒体探测与封装需要 `ffprobe` / `ffmpeg`，哔哩哔哩国际版与回退下载需要 `yt-dlp`，`nix develop` 均已提供

## 快速开始

```bash
nix develop
just check          # fmt + clippy + 测试 + 文档（与 CI check job 一致）
just resolve '<分享文本>'
just download '<分享文本>'
```

## 使用方式

```bash
# 解析分享链接或粘贴的分享文本（直接传入链接等价于 `mogu resolve`）
mogu 'https://www.bilibili.com/video/BV1GJ411x7h7'
mogu resolve --json '<分享文本>'

# 下载到 ./downloads，或指定输出目录
mogu download '<分享文本>'
mogu download --output ./media '<分享文本>'

# 按 resolve 的序号选择媒体来源，或只下载第一张图片
mogu download --source 0 '<分享文本>'
mogu download --first-only '<分享文本>'

# 查看已注册平台与本地凭证状态
mogu platforms
mogu platforms --check
mogu doctor
```

`download` 默认按 `{Platform}_{slug}.{ext}` 命名，并会重复使用已完整下载的本地文件；使用 `--force` 可强制重新下载。图片集与混合媒体会按媒体项目各存一个文件，视频会依次尝试备用来源直到成功为止。下载中的文件先写入 `.{hash}.part`，完成后才改为最终文件名，因此中断的下载不会留下挂着完整文件名的残缺文件。非交互模式下 `download` 每个文件只输出一行 `saved:` 或 `exists:`；含媒体网址的完整来源列表请使用 `resolve`。文章类平台还会额外产生带本地图片链接的 Markdown 文件。

## 凭证

全部 4 个支持登录的平台（`bilibili`、`douyin`、`twitter`、`weixin_channels`）均支持终端二维码登录，并将凭证、各平台代理与显示语言以 `0600` 权限保存到本地 SQLite 数据库（默认 `./mogu.db`，可用 `MOGU_DB` 指定路径）：

```bash
mogu auth login <platform>     # 终端二维码登录（原生 QR 或本地区网 QR 桥接）
mogu auth set <platform>       # 隐藏输入手动保存平台 Cookie
mogu auth status               # 查看各平台凭证状态
```

支持的运行时环境变量（若当前目录存在 `.env` 也会按白名单加载，示例见 [.env.example](./.env.example)）：

- `MOGU_DB` — SQLite 数据库路径（默认 `./mogu.db`）
- `MOGU_LANG` — 显示语言（`en`、`zh-CN`）
- `MOGU_OUT` — 默认下载目录（默认 `./downloads`）
- `MOGU_PROXY` — 全局备用代理地址
- `MOGU_FFPROBE` — `ffprobe` 可执行文件绝对路径
- `MOGU_YTDLP` — `yt-dlp` 可执行文件路径

## 开发

```bash
nix develop
just check
cargo test --locked <name>
just test-live                 # 标记为 ignore 的真实网络测试；所需环境变量请见 Justfile
```

## 致谢

- [ParseHub](https://github.com/z-mio/ParseHub)

## 更新日志

[CHANGELOG.md](./CHANGELOG.md)

## 许可证

[MIT](./LICENSE)
