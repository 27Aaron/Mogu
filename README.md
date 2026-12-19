# Mogu

**English** | [繁體中文](./README.zh-TW.md)

Rust library and CLI (`mogu`) for resolving social-media share links and downloading the linked media.

## Features

- Resolve share text or canonical URLs for every supported platform.
- Download videos, image sets, and article images through one secure downloader.
- Save article bodies as Markdown with local image links.
- Emit structured JSON for scripts and pipelines.
- Keep login credentials, proxies, and locale settings in a private SQLite database (`./mogu.db`, or `MOGU_DB`).

## Supported platforms

| Platform | ID | Content | Notes |
| --- | --- | --- | --- |
| Bangumi | `bangumi` | Topics / blogs + Markdown | Public API (`next.bgm.tv`); BBCode conversion |
| Bilibili | `bilibili` | Video / dynamics / audio / bilibili.tv | QR login unlocks higher quality |
| Coolapk | `coolapk` | Image sets / text + Markdown | Public web page; some posts need `shareKey` |
| Douban | `douban` | Group topics (video / images / GIF / Markdown) | Rexxar API; optional `DOUBAN_COOKIE` |
| Douyin | `douyin` | Video / image sets / LivePhoto | Signed mobile API + HTML fallback |
| Facebook | `facebook` | Video / reels | Via `yt-dlp`; no login |
| Instagram | `instagram` | Posts / reels / carousels | Browser TLS + multi-stage & `yt-dlp` fallback; optional `INSTAGRAM_COOKIE` |
| Jandan | `jandan` | Image sets / text + Markdown | Public article page; no login |
| Kuaishou | `kuaishou` | Short videos / photo atlases | HTML state + GraphQL fallback; optional `KUAISHOU_COOKIE` |
| Medium | `medium` | Articles + Markdown & images | Browser TLS GraphQL; no login |
| Pipix | `pipix` | Video / image sets / text | Public page; no login |
| Snapchat | `snapchat` | Spotlight / user videos | Via `yt-dlp`; no login |
| Threads | `threads` | Posts / carousels / videos / text | GraphQL API; optional `THREADS_COOKIE` |
| Tieba | `tieba` | Video / image sets / text + Markdown | Public thread page; no login |
| TikTok | `tiktok` | Videos / photo slideshows | HTML rehydration + `yt-dlp` fallback; optional `TIKTOK_COOKIE` |
| Toutiao | `toutiao` | Articles / video / micro-posts | Public page; no login |
| X (Twitter) | `twitter` | Tweets / videos / GIFs / X Articles | GraphQL API; optional `TWITTER_COOKIE` |
| Weibo | `weibo` | Video / image sets / LivePhoto / GIF / text | Public API; anonymous access |
| Weixin Official Account articles | `weixin_article` | Articles / image notes / text + Markdown | Public article page; no login |
| Weixin Channels | `weixin_channels` | Video | Requires `YUANBAO_COOKIE` (QR login) |
| Xiaohongshu | `xhs` | Notes / videos / watermark-free images / LivePhoto | PC/H5/guest fallback; optional `XHS_COOKIE` |
| Xiaoheihe | `xiaoheihe` | Video / image sets / GIF / articles | Pure-Rust `hkey` & device signing; no login |
| YouTube | `youtube` | Video / Shorts / Music | Via `yt-dlp`; optional `YOUTUBE_COOKIE` |
| Zhihu | `zhihu` | QA / Zhuanlan / Pins / Daily | Pure-Rust `x-zse-96` SM4 signer; requires `ZHIHU_COOKIE` (`d_c0`) |
| Zuiyou | `zuiyou` | Video / image sets / mixed media / text | Public share API; no login |

For article and rich-text platforms (`bangumi`, `coolapk`, `douban`, `jandan`, `medium`, `tieba`, `toutiao`, `twitter` X Articles, `weixin_article`, `xiaoheihe`, `zhihu`), `mogu download` also writes the article body as Markdown (`<Platform>_<post_id>.md`) with image links rewritten to the downloaded files. `mogu resolve --json` includes the Markdown body inline.

## Requirements

- Nix (recommended) or Rust 1.99.1+
- `ffprobe` / `ffmpeg` for media probing & remuxing, and `yt-dlp` for adaptive-stream platforms (`facebook`, `snapchat`, `youtube`, and fallback paths), all provided by `nix develop`

## Quick start

```bash
nix develop
just check          # fmt + clippy + tests + docs (matches the CI check job)
just resolve '<share text>'
just download '<share text>'
```

## Usage

```bash
# Resolve a share link or pasted share text (`mogu '<text>'` is shorthand for `mogu resolve`).
mogu 'https://www.bilibili.com/video/BV1GJ411x7h7'
mogu resolve --json '<share text>'

# Download to ./downloads, or choose an output directory.
mogu download '<share text>'
mogu download --output ./media '<share text>'

# Pick a source by its resolve index, or download only the first image.
mogu download --source 0 '<share text>'
mogu download --first-only '<share text>'

# Inspect registered platforms and local credential state.
mogu platforms
mogu platforms --check
mogu doctor
```

`download` writes files as `{Platform}_{slug}.{ext}` and reuses complete local files by default; pass `--force` to download again. Image sets and mixed posts save one file per media item, and a video keeps trying its fallback sources until one succeeds. A transfer in progress lives in a `.{hash}.part` file and only takes its final name once it is complete, so an interrupted run never leaves a truncated file under a finished name. In non-interactive mode `download` prints one `saved:` or `exists:` line per file; the full source list with media URLs is what `resolve` reports. For article platforms it also writes a Markdown sidecar with local image links.

## Credentials

Terminal QR login works for all 12 login-capable platforms (`bilibili`, `douban`, `douyin`, `instagram`, `kuaishou`, `threads`, `tiktok`, `twitter`, `weixin_channels`, `xhs`, `youtube`, `zhihu`) and stores credentials, per-platform proxies, and display locale in a private `0600` SQLite database (`./mogu.db` by default; override with `MOGU_DB`):

```bash
mogu auth login <platform>     # terminal QR login (native QR or local LAN QR bridge)
mogu auth set <platform>       # paste a platform Cookie interactively (hidden input)
mogu auth status               # inspect credential status across platforms
mogu bilibili login            # shorthand for Bilibili native QR login
mogu weixin login              # shorthand for Weixin Channels native QR login
```

Runtime environment variables (also loaded from `./.env` when present; see [.env.example](./.env.example)):

- `MOGU_DB` — SQLite database path (default `./mogu.db`)
- `MOGU_LANG` — display language (`en`, `zh-TW`, `zh-CN`, `ja`, `ru`)
- `MOGU_OUT` — default download directory (default `./downloads`)
- `MOGU_PROXY` — global fallback proxy URL
- `MOGU_FFPROBE` — absolute `ffprobe` executable path
- `MOGU_YTDLP` — `yt-dlp` executable path

## Development

```bash
nix develop
just check
cargo test --locked <name>
just test-live                 # ignored live tests; see the Justfile for required env vars
```

## Acknowledgements

- [ParseHub](https://github.com/z-mio/ParseHub)

## Changelog

[CHANGELOG.md](./CHANGELOG.md)

## License

[MIT](./LICENSE)
