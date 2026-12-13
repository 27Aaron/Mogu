# 新增平台

現有平台都遵循同一條處理鏈：

```text
分享文字 -> share.rs -> 正規化 URL -> resolver.rs -> 上游回應
                                               -> parse.rs -> ResolvedPost

mod.rs -> PlatformSpec -> 路由比對 + 能力說明 + 下載主機白名單/請求身分
```

`PlatformSpec` 是平台唯一的靜態註冊資訊。全域連結比對、CLI 能力說明與
`Mogu::media_downloader_for` 都從它讀取設定；不要在 downloader、CLI 或
`Mogu` 中再加入平台分支。

## 參考實作

複製 `src/platforms/bilibili/` 作為範本。每個平台固定包含 `mod.rs`、
`resolver.rs`、`share.rs`、`parse.rs`、`hosts.rs`、`tests.rs`；平台獨有邏輯
可再增加檔案（例如微信視頻號的 `api.rs` / `decrypt.rs`）。此佈局由
`tests/architecture.rs` 檢查。

`PlatformResolver` 已統一提供 `platform_id`、`extract_share_url` 與
`resolve_text`。具體實作只需註冊 `SPEC` 並實作 `resolve_url`；同名的公開固有
方法保留單平台呼叫的便利性。

## 註冊清單

1. 在 `PlatformId` 增加列舉值，並同步 `ALL`。`as_str`、`display_name`、
   `default_title` 等 `match` 由編譯器強制補齊；列舉值、`ALL`、`Platform`
   與相關 `match` 一律依 `as_str` 字母序排列。
2. 在 `platforms/mod.rs` 匯出模組與 Resolver，把 `SPEC` 加入
   `PLATFORM_SPECS` 與 `platform_spec`。`PLATFORM_SPECS` 的順序由
   `registry_covers_every_platform_in_match_order` 檢查，並同樣依
   `as_str` 字母序排列。
3. 在 `MoguBuilder` 增加建構方法；決定是否加入 `Mogu::new` 與 CLI
   預設設定，並維持相同的字母序。
4. 在 `lib.rs` 匯出需要公開的 Resolver 與相容常數。
5. 為 `share.rs` 寫接受/拒絕用例，為 `parse.rs` 提交去識別化的 fixture；真實
   網路測試維持 `#[ignore]`。
6. 更新 `README.md` 與 `README.zh-TW.md` 的平台列表並執行 `just check`。

下載器無需增加平台 `match`：只要 `SPEC` 中的主機白名單與請求身分正確，
`Mogu::media_downloader_for` 會自動使用它們。
