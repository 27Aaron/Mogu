# AGENTS.md

給在本儲存庫工作的程式碼代理（coding agent）的指引。保持簡短：若某條規則可由
編譯器、測試或 CI 強制執行，就放進那裡，不要寫在這裡。

## 指令

```bash
nix develop                     # 工具鏈、ffprobe、cargo 工具
just check                      # CI 閘門：fmt、clippy -D warnings、測試、lib-only 測試、文件
cargo test --locked <name>      # 單一測試
just test-douyin                # 需忽略的 live 測試；另有 test-wechat / test-bilibili
just resolve '<share text>'     # pk resolve
just download '<share text>'    # pk download
just doctor                     # 憑證與平台健康檢查
```

`just check` 與 `.github/workflows/ci.yml` 完全相同，不要削弱它。
`test-lib`（`cargo test --no-default-features --lib`）用來攔截 `cli` 特性洩漏
進函式庫；新的函式庫程式碼必須在沒有它時也能建置。

## 架構

每個平台都是同一條管線，一個階段一個模組：

```text
分享文字 -> share.rs    擷取並驗證主機 -> 正規化 URL
         -> resolver.rs HTTP、重新導向、總逾時（PlatformResolver）
         -> parse.rs    上游 JSON/HTML -> ResolvedPost

mod.rs -> PlatformSpec -> 路由 + 能力說明 + 媒體主機白名單 + 下載請求身分
```

`PlatformSpec` 是每個平台唯一的註冊來源。`PLATFORM_SPECS` 的順序就是分享文字
的比對順序；`ParseKit`、CLI 與 `MediaDownloader::for_platform` 都從它讀取策略。
新增平台時複製 `src/platforms/bilibili/`（參考實作）；不要在 downloader、CLI
或 `ParseKit` 中加入平台分支。

`ParseKit`（`hub.rs`）把輸入路由給第一個接受的 resolver，然後補齊缺少的尺寸
提示。下載安全邏輯位於 `media/downloader/`（主機白名單、DNS 釘選、SSRF 檢查、
續傳、回滾）。微信的加密前綴由 `platforms/wechat/decrypt.rs` 處理，並用
`media/bmff.rs` 驗證。

## 檢查無法強制的規則

- **下載是安全邊界。** 媒體 URL 必須維持僅 HTTPS、位於平台已審查的主機白名單、
  經 DNS 釘選，且解析到私有、連結本地或中繼資料位址時必須拒絕。絕不要為了讓
  下載成功而繞過 `MediaDownloader`（curl、原生 reqwest、`https` -> `http`）。
  只有在實際審查過某主機後，才可擴充 `REVIEWED_MEDIA_HOSTS`。
- **絕不暴露密鑰或簽名 URL。** Cookie、由 Cookie 衍生的標頭與簽名媒體 URL 不得
  出現在日誌、錯誤、panic 或 `Debug` 中。重用 `CookieCredential` 與現有會遮罩的
  `Debug` 實作；不要為持有上述資料的型別加上 `derive(Debug)`。
- **憑證只能經由 `auth::upsert_dotenv_var` 或登入指令持久化**，它們會以私有權限
  寫入 `.env.local`。不要手寫憑證檔案。
- **Live 上游測試維持 `#[ignore]`。** CI 絕不能依賴 Douyin、WeChat 或 Bilibili
  可達。`tests/fixtures/` 已去識別化；解析測試應使用它們。
- **上游格式會變。** 當 Douyin 簽名或私有 API 失效時，回傳具型別的 `Error` 並
  更新 `parse.rs` / fixture；不要耦合無關平台，也不要加入對已變更上游空轉的
  重試迴圈。
- 使用者可見的 CLI 文字是簡體中文；新訊息請保持一致。

## 何處查找

- `README.md` — 使用者導向的使用說明；新增平台時更新平台表。
- `docs/adding-platform.md` — 管線與註冊步驟。
- `Justfile` — 開發任務；`Cargo.toml` — 特性與 MSRV（已強制）。
