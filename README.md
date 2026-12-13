# Mogu

Rust library and CLI (`mogu`) for resolving social-media share links and downloading the linked media.

| Platform | Content | Notes |
| --- | --- | --- |
| WeChat Channels (`wechat`) | Video | Requires `YUANBAO_COOKIE` |
| WeChat Official Account articles (`wechat_article`) | Image sets + Markdown text | Public article page; no login |
| Jandan (`jandan`) | Image sets + Markdown text | Public article page; no login |
| Douyin (`douyin`) | Video / image sets | Signed mobile API; may break when upstream changes |
| Bilibili (`bilibili`) | Video | A login cookie unlocks higher quality |

For `wechat_article` and `jandan`, `mogu download` also writes the article body as Markdown (`<Platform>_<post_id>.md`) with image links rewritten to the downloaded files. `mogu resolve --json` includes the Markdown body inline.

```bash
nix develop
just check          # fmt + clippy + tests + docs (matches the CI check job)
just resolve '<share text>'
just download '<share text>'
```

QR login stores credentials in `.env.local`. You can also set `YUANBAO_COOKIE` / `BILIBILI_COOKIE` directly:

```bash
mogu wechat login              # QR scan -> YUANBAO_COOKIE
mogu bilibili login            # QR scan -> BILIBILI_COOKIE
mogu wechat status && mogu bilibili status
```

See [the platform adapter guide](./docs/adding-platform.md).

## Acknowledgements

- [ParseHub](https://github.com/z-mio/ParseHub)

## License

[MIT](./LICENSE)
