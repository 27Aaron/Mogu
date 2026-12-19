# Mogu

[English](./README.md) | **繁體中文**

用於解析社群媒體分享連結並下載對應媒體的 Rust 函式庫與命令列工具（`mogu`）。

## 功能

- 解析各平台分享文字或標準連結。
- 透過統一的安全下載器下載影片、圖片集與文章圖片。
- 將文章正文儲存為 Markdown，並把圖片連結改寫為本機檔案。
- 輸出結構化 JSON，便於腳本與管線處理。
- 登入憑證、代理與語言設定統一儲存在權限受限的 SQLite 資料庫（`./mogu.db`，可用 `MOGU_DB` 覆蓋）。

## 支援的平台

| 平台 | ID | 內容 | 說明 |
| --- | --- | --- | --- |
| Bangumi | `bangumi` | 討論 / 日誌 + Markdown | 公開 API（`next.bgm.tv`），支援 BBCode 轉換 |
| 嗶哩嗶哩 | `bilibili` | 影片 / 動態 / 音訊 / 國際版 | QR 碼登入可解鎖更高畫質 |
| 酷安 | `coolapk` | 圖片集 / 純文字 + Markdown | 公開網頁；部分動態需要 `shareKey` |
| 豆瓣 | `douban` | 小組話題（影片 / 圖片 / 動圖 / Markdown） | Rexxar API；可選 `DOUBAN_COOKIE` |
| 抖音 | `douyin` | 影片 / 圖片集 / 實況照片 | 簽名行動端 API + 網頁回退 |
| Facebook | `facebook` | 影片 / Reels | 透過 `yt-dlp` 解析與下載；無需登入 |
| Instagram | `instagram` | 貼文 / Reels / 輪播 | 瀏覽器 TLS + 多階段與 `yt-dlp` 回退；可選 `INSTAGRAM_COOKIE` |
| 煎蛋 | `jandan` | 圖片集 / 純文字 + Markdown | 公開文章頁，無需登入 |
| 快手 | `kuaishou` | 短影片 / 圖集 | 網頁狀態 + GraphQL 回退；可選 `KUAISHOU_COOKIE` |
| Medium | `medium` | 文章 + Markdown 與圖片 | 瀏覽器 TLS GraphQL；無需登入 |
| 皮皮蝦 | `pipix` | 影片 / 圖片集 / 純文字 | 公開頁面，無需登入 |
| Snapchat | `snapchat` | Spotlight / 使用者影片 | 透過 `yt-dlp` 解析與下載；無需登入 |
| Threads | `threads` | 貼文 / 輪播圖影 / 純文字 | GraphQL API；可選 `THREADS_COOKIE` |
| 貼吧 | `tieba` | 影片 / 圖片集 / 純文字 + Markdown | 公開帖子頁，無需登入 |
| TikTok | `tiktok` | 影片 / 圖集輪播 | 網頁解析 + `yt-dlp` 回退；可選 `TIKTOK_COOKIE` |
| 今日頭條 | `toutiao` | 文章 / 影片 / 微頭條 | 公開頁面，無需登入 |
| X (Twitter) | `twitter` | 推文 / 影片 / GIF / X 長文 | GraphQL API；可選 `TWITTER_COOKIE` |
| 微博 | `weibo` | 影片 / 圖片集 / 實況照片 / GIF / 純文字 | 公開 API，匿名存取 |
| 微信公眾號文章 | `weixin_article` | 文章 / 圖文（小綠書）/ 純文字 + Markdown | 公開文章頁，無需登入 |
| 微信視頻號 | `weixin_channels` | 影片 | 需要 `YUANBAO_COOKIE`（支援 QR 碼登入） |
| 小紅書 | `xhs` | 筆記 / 影片 / 無浮水印圖片 / 實況照片 | PC / H5 / 訪客多階段回退；可選 `XHS_COOKIE` |
| 小黑盒 | `xiaoheihe` | 影片 / 圖片集 / GIF / 文章 | 純 Rust `hkey` 與裝置指紋簽名；無需登入 |
| YouTube | `youtube` | 影片 / Shorts / Music | 透過 `yt-dlp` 解析與下載；可選 `YOUTUBE_COOKIE` |
| 知乎 | `zhihu` | 問答 / 專欄 / 想法 / 日報 | 純 Rust `x-zse-96` SM4 簽名；需 `ZHIHU_COOKIE`（含 `d_c0`） |
| 最右 | `zuiyou` | 影片 / 圖片集 / 混合媒體 / 純文字 | 公開分享 API，無需登入 |

對於文章與富文本平台（`bangumi`、`coolapk`、`douban`、`jandan`、`medium`、`tieba`、`toutiao`、`twitter` X 長文、`weixin_article`、`xiaoheihe`、`zhihu`），`mogu download` 還會把正文儲存為 Markdown（`<Platform>_<post_id>.md`），並把圖片連結改寫為已下載的本機檔案。`mogu resolve --json` 會內嵌回傳 Markdown 正文。

## 環境需求

- Nix（推薦）或 Rust 1.99.1+
- 媒體探測與封裝需要 `ffprobe` / `ffmpeg`，外部串流平台（`facebook`、`snapchat`、`youtube` 與回退路徑）需要 `yt-dlp`，`nix develop` 均已提供

## 快速開始

```bash
nix develop
just check          # fmt + clippy + 測試 + 文件（與 CI check job 一致）
just resolve '<分享文字>'
just download '<分享文字>'
```

## 使用方式

```bash
# 解析分享連結或貼上的分享文字（直接傳入連結等價於 `mogu resolve`）
mogu 'https://www.bilibili.com/video/BV1GJ411x7h7'
mogu resolve --json '<分享文字>'

# 下載到 ./downloads，或指定輸出目錄
mogu download '<分享文字>'
mogu download --output ./media '<分享文字>'

# 依 resolve 的序號選擇媒體來源，或只下載第一張圖片
mogu download --source 0 '<分享文字>'
mogu download --first-only '<分享文字>'

# 查看已註冊平台與本機憑證狀態
mogu platforms
mogu platforms --check
mogu doctor
```

`download` 預設依 `{Platform}_{slug}.{ext}` 命名，並會重複使用已完整下載的本機檔案；使用 `--force` 可強制重新下載。圖片集與混合媒體會依媒體項目各存一個檔案，影片會依序嘗試備用來源直到成功為止。下載中的檔案先寫入 `.{hash}.part`，完成後才改為最終檔名，因此中斷的下載不會留下掛著完整檔名的殘缺檔案。非互動模式下 `download` 每個檔案只輸出一行 `saved:` 或 `exists:`；含媒體網址的完整來源列表請使用 `resolve`。文章類平台還會額外產生帶本機圖片連結的 Markdown 檔案。

## 憑證

所有 12 個支援登入的平台（`bilibili`、`douban`、`douyin`、`instagram`、`kuaishou`、`threads`、`tiktok`、`twitter`、`weixin_channels`、`xhs`、`youtube`、`zhihu`）均支援終端機 QR Code 登入，並將憑證、各平台代理與顯示語言以 `0600` 權限儲存到本機 SQLite 資料庫（預設 `./mogu.db`，可用 `MOGU_DB` 指定路徑）：

```bash
mogu auth login <platform>     # 終端機 QR Code 登入（原生 QR 或本機區網 QR 橋接）
mogu auth set <platform>       # 隱藏輸入手動儲存平台 Cookie
mogu auth status               # 查看各平台憑證狀態
mogu bilibili login            # 嗶哩嗶哩原生 QR 快捷登入
mogu weixin login              # 微信視頻號原生 QR 快捷登入
```

支援的執行期環境變數（若目前目錄存在 `.env` 亦會依白名單載入，範例見 [.env.example](./.env.example)）：

- `MOGU_DB` — SQLite 資料庫路徑（預設 `./mogu.db`）
- `MOGU_LANG` — 顯示語言（`en`、`zh-TW`、`zh-CN`、`ja`、`ru`）
- `MOGU_OUT` — 預設下載目錄（預設 `./downloads`）
- `MOGU_PROXY` — 全域備用代理網址
- `MOGU_FFPROBE` — `ffprobe` 執行檔絕對路徑
- `MOGU_YTDLP` — `yt-dlp` 執行檔路徑

## 開發

```bash
nix develop
just check
cargo test --locked <name>
just test-live                 # 標記為 ignore 的真實網路測試；所需環境變數請見 Justfile
```

## 致謝

- [ParseHub](https://github.com/z-mio/ParseHub)

## 變更紀錄

[CHANGELOG.md](./CHANGELOG.md)

## 授權條款

[MIT](./LICENSE)
