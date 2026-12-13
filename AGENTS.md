# AGENTS.md

Guidance for coding agents working in this repository. Keep it short: if a rule
can be enforced by the compiler, a test, or CI, put it there instead.

## Commands

```bash
nix develop                     # toolchain, ffprobe, cargo tools
just check                      # CI gate: fmt, clippy (all/no-default), tests, docs
cargo test --locked <name>      # single test
just test-douyin                # ignored live test; see also test-weixin-channels / test-bilibili
just resolve '<share text>'     # mogu resolve
just download '<share text>'    # mogu download
just doctor                     # credential and platform health
```

`just check` matches the core CI `check` job; do not weaken it.
`clippy-lib` and `test-lib` (`--no-default-features --lib`) catch `cli` feature
leaks into the library; new library code must build without that feature.

## Architecture

Every platform follows the same pipeline, one module per stage:

```text
share text -> share.rs    extract and validate host -> canonical URL
           -> resolver.rs HTTP, redirects, total timeout (PlatformResolver)
           -> parse.rs    upstream JSON/HTML -> ResolvedPost

mod.rs -> PlatformSpec -> routing + capability note + media host allowlist + download identity
```

`PlatformSpec` is the single per-platform registry. `PLATFORM_SPECS` order is
the share-text match order; `Mogu`, the CLI, and `Mogu::media_downloader_for`
read policy from it. To add a platform, copy `src/platforms/bilibili/` (the
reference adapter); do not add platform branches to the downloader, CLI, or
`Mogu`.

`Mogu` (`hub.rs`) routes input to the first resolver that accepts it, then fills
missing size hints. Download security lives in `media/downloader/` (host
allowlist, DNS pinning, SSRF checks, resume, rollback). Weixin's encrypted
prefix is handled by `platforms/weixin_channels/decrypt.rs` and validated with
`media/bmff.rs`.

## Rules that checks cannot enforce

- **Downloads are a security boundary.** Media URLs must stay HTTPS-only, on the
  platform's reviewed host allowlist, DNS-pinned, and rejected when they resolve
  to private, link-local, or metadata addresses. Never bypass `MediaDownloader`
  (curl, raw reqwest, `https` -> `http`) to make a download succeed. Extend a
  `REVIEWED_MEDIA_HOSTS` list only for a host you have reviewed.
- **Never expose secrets or signed URLs.** Cookies, cookie-derived headers, and
  signed media URLs must not reach logs, errors, panics, or `Debug`. Reuse
  `CookieCredential` and the existing redacting `Debug` implementations; do not
  add `derive(Debug)` to a type that holds either.
- **Persist credentials only through `auth::upsert_dotenv_var` or the login
  commands**, which write `.env.local` with private permissions. Do not
  hand-write credential files.
- **Keep platform order alphabetical.** `PlatformId` variants, `ALL`,
  `PLATFORM_SPECS`, `platform_spec`, `Platform`, and the README platform table
  all follow `PlatformId::as_str` order.
- **Keep host allowlists sorted.** Every `REVIEWED_MEDIA_HOSTS` and
  `REVIEWED_API_HOSTS` list stays in byte order, so diffs stay reviewable.
- **Keep live upstream tests `#[ignore]`.** CI must never depend on Douyin,
  Weixin, Jandan, Pipix, Tieba, Toutiao, Weibo, Zuiyou, or Bilibili being
  reachable. `tests/fixtures/` are sanitized; parse tests should use them.
- **Upstream formats change.** When Douyin signing or a private API breaks,
  return a typed `Error` and update `parse.rs` / fixtures; do not couple
  unrelated platforms or add retry loops that spin on a changed upstream.
- **Never translate a string that is matched against upstream.** Simplified
  Chinese literals compared to live Weixin, Douyin, or Yuanbao payloads stay
  verbatim, even though the rest of the codebase is Traditional Chinese. Mark
  the ones in code with a comment so nobody "fixes" them.

## Language

`docs/*.md`, `README.zh-TW.md`, and `CHANGELOG.md` are Traditional Chinese. Code
comments, `README.md`, and this file are English; `README.md` stays the default.
Runtime CLI messages and error strings are Traditional Chinese; use Taiwan
terminology (`影片`, `網路`, `連結`, `位元率`, `解析度`, `登入`) over the mainland
variants.

## Where to look

- `README.md` — user-facing usage; update the platform table when adding one.
- `README.zh-TW.md` — Traditional Chinese translation; keep it in sync with `README.md`.
- `docs/adding-platform.md` — pipeline and registration steps.
- `CHANGELOG.md` — user-visible changes; add a `未發布` entry as they land.
- `Justfile` — developer tasks; `Cargo.toml` — features and MSRV (enforced).
