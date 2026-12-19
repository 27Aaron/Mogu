# AGENTS.md

Guidance for coding agents. Keep this file short: structural rules (module layout, alphabetical platform order, sorted host allowlists, README table sync, `#[ignore]` live tests, CLI state DB isolation) are enforced by `tests/architecture.rs` and CI—do not duplicate them here.

## Commands

- `just check` — full CI gate (`fmt`, `clippy` all/no-default, `test` all/no-default, `doc`). Run before finishing; do not weaken it.
- `nix develop` — provides toolchain, `ffmpeg`/`ffprobe`, `yt-dlp`, and cargo tools.

## Rules checks cannot enforce

- **Downloads are a security boundary.** Route direct HTTP(S) downloads through `MediaDownloader` (no ad-hoc `curl`, raw `reqwest`, or `https` → `http` downgrade), and only add reviewed hosts to `REVIEWED_MEDIA_HOSTS`.
- **External tools are allowed when pragmatic.** Delegating complex extraction, adaptive-stream downloads, or remuxing to sanctioned CLI tools (e.g., `yt-dlp`, `ffmpeg`/`ffprobe`) is fine when native Rust would be fragile or high-maintenance. Invoke them directly via `Command` without a shell (separate user URLs/paths with `--`), pass cookies only via `0600` temp files cleaned up on exit/cancel, bound execution with timeouts, and return a typed `Error` when a binary is missing.
- **Never expose secrets or signed URLs.** Cookies, cookie-derived headers, and signed media URLs must never reach logs, errors, panics, or `Debug`. Reuse `CookieCredential` and redacting `Debug` impls; do not add `#[derive(Debug)]` to types holding either.
- **Handle upstream drift cleanly.** When a private API or signing scheme breaks, return a typed `Error` and update `parse.rs` / sanitized `tests/fixtures/`; do not couple unrelated platforms or add blind retry loops.
- **Never translate upstream-matched strings.** Simplified Chinese literals compared against live upstream payloads (e.g., Weixin, Douyin, Yuanbao) must stay verbatim, marked with a comment so nobody "fixes" them.

## Language

- Runtime CLI messages, error strings, `README.zh-TW.md`, and `CHANGELOG.md`: Traditional Chinese with Taiwan terminology (`影片`, `網路`, `連結`, `位元率`, `解析度`, `登入`).
- Code comments, `README.md`, and `AGENTS.md`: English.
