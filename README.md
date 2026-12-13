# Mogu

**English** | [繁體中文](./README.zh-TW.md)

Rust library and CLI (`mogu`) for resolving social-media share links and downloading the linked media.

## Features

- Resolve share text or canonical URLs for every supported platform.
- Download videos, image sets, and article images through one secure downloader.
- Save article bodies as Markdown with local image links.
- Emit structured JSON for scripts and pipelines.
- Keep login credentials in a private `.env.local`.

## Supported platforms

| Platform | ID | Content | Notes |
| --- | --- | --- | --- |
| Bilibili | `bilibili` | Video | A login cookie unlocks higher quality |
| Coolapk | `coolapk` | Image sets + Markdown text | Public web page; some posts need `shareKey` |
| Douyin | `douyin` | Video / image sets | Signed mobile API; may break when upstream changes |
| Jandan | `jandan` | Image sets + Markdown text | Public article page; no login |
| Pipix | `pipix` | Video / image sets | Public page; no login |
| Tieba | `tieba` | Video / image sets + Markdown text | Public thread page; no login |
| Toutiao | `toutiao` | Articles / video / micro-posts | Public page; no login |
| Weibo | `weibo` | Video / image sets / mixed media | Public API; anonymous access |
| Weixin Official Account articles | `weixin_article` | Image sets + Markdown text | Public article page; no login |
| Weixin Channels | `weixin_channels` | Video | Requires `YUANBAO_COOKIE` |
| Zuiyou | `zuiyou` | Video / image sets / mixed media | Public share API; no login |

For `coolapk`, `jandan`, `tieba`, `toutiao`, and `weixin_article`, `mogu download` also writes the article body as Markdown (`<Platform>_<post_id>.md`) with image links rewritten to the downloaded files. `mogu resolve --json` includes the Markdown body inline.

## Requirements

- Nix (recommended) or Rust 1.99.1+
- `ffprobe` for media probing, provided by `nix develop`

## Quick start

```bash
nix develop
just check          # fmt + clippy + tests + docs (matches the CI check job)
just resolve '<share text>'
just download '<share text>'
```

## Usage

```bash
# Resolve a share link or pasted share text.
mogu resolve 'https://www.bilibili.com/video/BV1GJ411x7h7'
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

QR login stores credentials in `.env.local` with private permissions. You can also set `YUANBAO_COOKIE` / `BILIBILI_COOKIE` directly:

```bash
mogu bilibili login            # QR scan -> BILIBILI_COOKIE
mogu weixin login              # QR scan -> YUANBAO_COOKIE
mogu bilibili status && mogu weixin status
```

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
