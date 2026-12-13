# 變更紀錄

## [未發布]

### 新增

- 五個平台適配器：Bilibili、Douyin、Jandan、微信公眾號文章、微信視頻號。每個
  都提供分享文字擷取、具總逾時的解析器、上游解析模組，以及經審查的媒體主機
  白名單。
- 微信視頻號：支援 `channels.weixin.qq.com/finder-preview/pages/sph?id=...`
  形式的預覽分享連結，並正規化為 `weixin.qq.com/sph/...`。
- 酷安（Coolapk）平台適配器：解析公開動態的標題、正文與圖片；`shareKey` /
  `s` 只用於請求，不會寫入正規化連結或輸出。
- 貼吧（Tieba）平台適配器：解析公開帖子的標題、正文、影片與圖片集；以匿名
  `tbs` 與簽章請求呼叫公開端點，無需登入。
- 皮皮蝦（Pipix）平台適配器：展開短連結、解碼頁面資料，解析公開貼文的影片或
  圖片集，無需登入。
- 最右（Zuiyou）平台適配器：解析公開分享貼文的影片、圖片集與混合媒體，並將
  上游刪除與錯誤回應轉為具型別的錯誤。
- 混合媒體（`ContentKind::Mixed`）支援：影片與圖片依原始順序視為獨立檔案，
  CLI 會一次下載全部，也可用 `--source` 或 `--first-only` 指定。
- 微博（Weibo）平台適配器：解析狀態、手機、TV 與短連結，支援圖片、影片、
  GIF、實況照片與混合媒體；需要時於適配器內取得匿名訪客憑證。
- 今日頭條（Toutiao）平台適配器：解析文章、影片與微頭條，支援文章內嵌影片、
  圖片與混合媒體，並依文件順序保留媒體。
- `MediaDownloader`：僅允許 HTTPS 的下載，具備 DNS pinning、拒絕私有、
  link-local 與 metadata 位址、續傳，以及失敗時的回滾。
- CLI 命令面：`mogu resolve`、`mogu download`、`mogu platforms`、
  `mogu doctor`，以及 Bilibili 與微信視頻號的 QR Code 登入輔助命令。
- 文章類平台會在已下載的圖片旁額外產生 Markdown 檔，並把圖片連結改寫為本機
  檔案。
- `tests/architecture.rs` 現在會固定平台的字母序與白名單的排序，兩者一旦漂移
  就會讓 CI 失敗。

### 變更

- 平台 ID 由 `wechat_article`、`wechat_channels` 更名為 `weixin_article`、
  `weixin_channels`。舊值仍可反序列化，也仍能透過 `PlatformId::parse` 解析。
- CLI 子命令由 `mogu wechat` 更名為 `mogu weixin`。`mogu wechat` 仍以隱藏別名
  保留。
- `PlatformId::ALL`、`PLATFORM_SPECS` 與 README 平台表格一律依
  `PlatformId::as_str` 的字母序排列。
- `MediaSourceKind` 與 `ContentKind` 的變體改為字母序。
- 執行期 CLI 輸出與錯誤訊息改為繁體中文，並採用台灣術語（影片、網路、連結、
  位元率、解析度、登入）。需與上游頁面逐字比對的字串仍保留簡體中文。
- 最低支援的 Rust 版本提升至 1.99.1。

### 修正

- 抖音改以簽章行動端 API（裝置註冊搭配 Gorgon/Ladon/Argus 簽署器）恢復解析，
  讓公開分享連結重新可用。
- 抖音：保留同一清晰度的所有 CDN 鏡像作為備援，並讀取 `image_post_info` 圖集的
  `display_image` 尺寸。
- 抖音：已刪除或限流的作品不再重複註冊裝置與重送整輪詳情請求，避免無謂的風控
  風險。
- 微信視頻號：將元寶的登入失效與內容不存在回應分別對應到「需重新登入」與
  「內容不存在」，不再一律回報為上游結構變更。
- 嗶哩嗶哩：匿名請求取得並帶上 `buvid3` / `buvid4`，並將風控回應（HTTP 412、
  API -352）對應為「請求過於頻繁」。
- 儲存錯誤保留底層的 `std::io::Error` source，呼叫端可以檢查原始失敗原因，
  而不是只有一段被壓平後的訊息。

[未發布]: https://github.com/27Aaron/Mogu/commits/main
