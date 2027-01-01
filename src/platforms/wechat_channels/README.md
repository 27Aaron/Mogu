# 微信视频号解析

## 支持链接

- `https://weixin.qq.com/sph/{id}`（分享短链）
- `https://channels.weixin.qq.com/finder-preview/pages/sph?id={id}`（预览页链接）
- 分享文案中包含上述链接也可以直接提取

## Cookie

微信视频号的播放地址需要通过腾讯元宝的解析接口换取临时 `generalToken`，因此**必须**配置登录 `yuanbao.tencent.com` 后的 Cookie。

推荐直接使用终端扫码登录（通过微信开放平台扫码，自动把元宝 Cookie 保存到 `prism.db`）：

```bash
prism login wechat_channels
```

也可以手动粘贴 Cookie（输入不回显）：

```bash
prism set cookie wechat_channels
```

或者解析时临时传入：`prism parse --cookie "hy_user=...; hy_token=..." <链接>`。

## 流程

代码集中在 `mod.rs`，对外导出 `link` / `api` / `parse` / `login` 子模块：

1. `link`：提取链接、校验域名与路径，统一规范化为 `https://weixin.qq.com/sph/{id}`
2. `api`：
   - `POST https://yuanbao.tencent.com/api/weixin/get_parse_result`（携带元宝 Cookie）
     - 请求体 `{"type":"video_channel_url","url":"https://weixin.qq.com/sph/{id}","scene":1}`
     - 从返回的 `data.playable_url` 查询参数中提取 `token` 与 `eid`
     - HTTP `401` 或 `error.code == "20000"` 视为 Cookie 失效（`LoginRequired`）
   - `POST https://channels.weixin.qq.com/finder-preview/api/feed/get_feed_info?_rid=...&_pageUrl=...`
     - 请求体 `{"baseReq":{"generalToken":token},"exportId":eid}`（不携带 Cookie）
3. `parse`：解析 `data.feedInfo`
   - 视频地址优先级：`h264VideoInfo.videoUrl` → `videoUrl` → `h265VideoInfo.videoUrl`，其余作为 `backup_urls`
   - 标题/正文取自 `feedInfo.description`，作者取自 `authorInfo.nickname`，封面取自 `feedInfo.coverUrl`
   - 缺失时回退到元宝接口返回的 `desc` / `author` / `cover_url`
   - 媒体 URL 统一升级 HTTPS，并限制在 `finder.video.qq.com` 域名
   - `data.errMsg` 含错误文案（如“此内容暂时无法播放”）时返回 `ContentUnavailable`
4. `login`：终端二维码登录（`prism login wechat_channels`）
   - 打开微信开放平台 `qrconnect` 页面，下载二维码 JPEG 并在终端用半块字符渲染
   - 轮询 `lp.open.weixin.qq.com/connect/l/qrconnect`，确认后用一次性 `code` 调 `https://yuanbao.tencent.com/api/joint/login` 换取 Cookie
   - 校验 Cookie 同时包含 `hy_user` 以及 `hy_token` / `token` / `yuanbao_token` 之一后写入 `prism.db`

## 下载

- 下载媒体时携带 `Origin: https://channels.weixin.qq.com`、`Referer: https://channels.weixin.qq.com/` 和浏览器 UA
- 媒体地址带签名且有时效，解析后应尽快下载

## 测试链接

- 视频：<https://weixin.qq.com/sph/AsY73ArUoY>
- 预览页：<https://channels.weixin.qq.com/finder-preview/pages/sph?id=sph/AsY73ArUoY>

## 测试

```bash
cargo test --test wechat_channels_parse
# 需要先扫码登录（或设置环境变量 PRISM_WECHAT_CHANNELS_COOKIE）
cargo run -- login wechat_channels
cargo test --test wechat_channels_live -- --ignored
```
