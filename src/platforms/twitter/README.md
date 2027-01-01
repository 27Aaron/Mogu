# Twitter / X 解析

## 支持链接

- `https://x.com/{user}/status/{id}`
- `https://twitter.com/{user}/status/{id}`
- `https://mobile.twitter.com/{user}/status/{id}`
- `https://x.com/i/status/{id}`、`https://x.com/i/web/status/{id}`
- `https://x.com/{user}/status/{id}/photo/1`、`.../video/1`
- 分享镜像：`fixupx.com`、`fxtwitter.com`、`vxtwitter.com`
- 分享文案中包含上述链接也可以直接提取

## 流程

代码集中在 `mod.rs`，对外导出 `link` / `api` / `parse` 三个子模块：

1. `link`：从分享文案提取链接，校验域名和状态路径，统一规范化为 `https://x.com/{user}/status/{id}`
2. `api`：请求 X 公开 GraphQL 接口 `TweetResultByRestId`
   - 普通公开推文**不需要登录**，直接带网页端公开 Bearer Token 请求
   - 可选 Cookie：保存的 Cookie 中带 `ct0` 时会附加 `x-csrf-token`
   - 默认 Bearer / 查询 ID 定义在 `mod.rs`，可用 `PRISM_TWITTER_BEARER`、`PRISM_TWITTER_QUERY_ID` 覆盖
3. `parse`：解析为统一的 `Post` / `MediaItem`
   - 正文：优先 `note_tweet` 长文，否则 `legacy.full_text`；去掉媒体 `t.co` 链接并展开普通短链
   - 媒体：优先 `extended_entities.media`（回退 `entities.media`）
     - `photo` → 图片，原图 `?name=orig`，缩略图 `?name=small`
     - `video` → 从 `video_info.variants` 选择码率最高的 mp4，其余 mp4 作为备用链接
     - `animated_gif` → GIF，同样选择最高质量 mp4
   - 转推/引用：自身没有媒体时回退到 `retweeted_status_result` / `quoted_status_result`
   - 媒体 URL 限定在 `pbs.twimg.com`、`video.twimg.com`

## 下载

- 图片和视频 CDN 均支持 Range，大文件自动走分片下载
- 视频保存为 `.mp4`，图片按 URL 后缀保存为 `.jpg` / `.png`
- 下载请求带 `Referer: https://x.com/` 和浏览器 UA

## 测试链接（均来自 NASA）

- 纯文字：<https://x.com/NASA/status/2137866262650687852>
- 图片：<https://x.com/NASA/status/2138009661886365950>
- 视频：<https://x.com/NASA/status/2138297002676863173>
- 其他 URL 形式：
  - <https://twitter.com/NASA/status/2138009661886365950>
  - <https://x.com/i/status/2138009661886365950>
  - <https://x.com/NASA/status/2138009661886365950/photo/1>

## 测试

```bash
cargo test --test twitter_parse
cargo test --test twitter_live -- --ignored
```
