# Mogu

**English** | [简体中文](./README.zh-CN.md)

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
| Bilibili | `bilibili` | Video / dynamics / audio / bilibili.tv | QR login unlocks higher quality |
| Douyin | `douyin` | Video / image sets / LivePhoto | Signed mobile API + HTML fallback |
| X (Twitter) | `twitter` | Tweets / videos / GIFs / X Articles | GraphQL API; optional `TWITTER_COOKIE` |
| Weibo | `weibo` | Video / image sets / LivePhoto / GIF / text | Public API; anonymous access |
| Weixin Channels | `weixin_channels` | Video | Requires `YUANBAO_COOKIE` (QR login) |

For rich-text posts (such as X Articles), `mogu download` also writes the body as Markdown (`<Platform>_<post_id>.md`) with image links rewritten to the downloaded files. `mogu resolve --json` includes the Markdown body inline.

## Requirements

- Nix (recommended) or Rust 1.99.1+
- `ffprobe` / `ffmpeg` for media probing & remuxing, and `yt-dlp` for Bilibili international/fallback downloads, all provided by `nix develop`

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

Terminal QR login works for all 4 login-capable platforms (`bilibili`, `douyin`, `twitter`, `weixin_channels`) and stores credentials, per-platform proxies, and display locale in a private `0600` SQLite database (`./mogu.db` by default; override with `MOGU_DB`):

```bash
mogu auth login <platform>     # terminal QR login (native QR or local LAN QR bridge)
mogu auth set <platform>       # paste a platform Cookie interactively (hidden input)
mogu auth status               # inspect credential status across platforms
```

Runtime environment variables (also loaded from `./.env` when present; see [.env.example](./.env.example)):

- `MOGU_DB` — SQLite database path (default `./mogu.db`)
- `MOGU_LANG` — display language (`en`, `zh-CN`)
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
