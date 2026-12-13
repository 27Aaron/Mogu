# 變更紀錄

## [未發布]

## [0.1.0] - 2026-12-13

首個公開版本。

### 新增

- 支援 11 個平台：嗶哩嗶哩、酷安、抖音、煎蛋、皮皮蝦、貼吧、今日頭條、微博、
  微信公眾號文章、微信視頻號與最右。每個平台都能從分享文字擷取連結，並正規化
  為一致的網址格式。
- 支援影片、圖片集、文章與混合媒體；混合媒體依原始順序視為獨立檔案，可用
  `--source` 指定單一來源，或以 `--first-only` 只下載第一張圖片。
- `MediaDownloader`：僅允許 HTTPS，具備 DNS pinning、拒絕私有、link-local 與
  metadata 位址、續傳，以及失敗時的回滾。
- CLI：`mogu resolve`、`mogu download`、`mogu platforms`、
  `mogu doctor`。`resolve --json` 輸出結構化結果，適合腳本與管線；
  `download` 支援 `--output`、`--force`、`--source` 與 `--first-only`。
- 文章類平台會在已下載的圖片旁額外產生 Markdown 檔，並把圖片連結改寫為本機
  檔案。
- 嗶哩嗶哩與微信視頻號支援 QR Code 登入；憑證寫入權限受限的 `.env.local`，
  也可直接設定 `BILIBILI_COOKIE` 或 `YUANBAO_COOKIE`。
- 微信視頻號支援 `channels.weixin.qq.com/finder-preview/pages/sph?id=...`
  形式的預覽分享連結，並正規化為 `weixin.qq.com/sph/...`。
- 酷安動態的 `shareKey` / `s` 只用於請求，不會寫入正規化連結或輸出。
- 上游刪除、限流或登入失效會轉為具型別的錯誤，例如「內容不存在」與「需重新
  登入」，而不是籠統的上游失敗。

[未發布]: https://github.com/27Aaron/Mogu/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/27Aaron/Mogu/releases/tag/v0.1.0
