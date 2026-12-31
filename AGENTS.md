# AGENTS.md

Guidance for coding agents. Keep this file short. `just check` runs the enforced checks (formatting, clippy, tests, docs); `tests/architecture.rs` also verifies locale catalog ordering and that source modules stay independent.

## Commands

- `just check` — full CI gate (`fmt`, `clippy` all/no-default, `test` all/no-default, `doc`). Run before finishing; do not weaken it.
- `nix develop` — provides toolchain, `ffmpeg`/`ffprobe`, `yt-dlp`, and cargo tools.

## Rules checks cannot enforce

- **Downloads are a security boundary.** Route direct HTTP(S) downloads through `MediaDownloader` (no ad-hoc `curl`, raw `reqwest`, or `https` → `http` downgrade).
- **External tools are allowed when pragmatic.** Invoke sanctioned CLI tools (e.g., `yt-dlp`) directly via `Command` without a shell, pass credentials only via `0600` temp files cleaned up on exit/cancel, bound execution with timeouts, and return a typed `Error` when a binary is missing.
- **Never expose secrets or signed URLs.** Credentials and signed media URLs must never reach logs, errors, panics, or `Debug`.

## Language

- Runtime CLI messages, error strings, `README.zh-CN.md`, and `CHANGELOG.md`: Simplified Chinese with Mainland terminology.
- Code comments, `README.md`, and `AGENTS.md`: English.
