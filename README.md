# Mogu

**English** | [简体中文](./README.zh-CN.md)

Core media download infrastructure for Mogu. Platform adapters are intentionally absent while the platform layer is being rebuilt.

## Core modules

- `media::downloader` — secure HTTP(S) media downloader (HTTPS-only, SSRF allowlist, streaming writes, resume, segments, decryption hooks).
- `media::ytdlp` — sandboxed `yt-dlp` adapter for external tools.
- `media::bmff` — MP4/BMFF header validation.
- `model` — generic media source/post data types.
- `error` / `i18n` — typed errors and `en` / `zh-CN` locale catalogs.

## CLI

```bash
mogu --lang zh-CN set lang zh-CN   # save display language
mogu set lang                       # show current language
mogu set lang --clear               # clear saved language
mogu doctor                         # check external tools
mogu completions zsh                # shell completions
```

Runtime environment variables (also loaded from `./.env` when present; see [.env.example](./.env.example)):

- `MOGU_DB` — SQLite state database path (default `./mogu.db`)
- `MOGU_LANG` — display language (`en`, `zh-CN`)
- `MOGU_FFPROBE` — `ffprobe` executable path
- `MOGU_YTDLP` — `yt-dlp` executable path

## Development

```bash
nix develop
just check
cargo test --locked <name>
```

## License

[MIT](./LICENSE)
