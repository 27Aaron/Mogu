# Bilibili 解析

## 支持链接

- `https://www.bilibili.com/video/{BV号}`（支持 `?p={page}` 分 P）
- `https://www.bilibili.com/video/av{aid}`（自动转换为 BV 号）
- `https://m.bilibili.com/video/{BV号}`、带语言前缀的 `/en/video/...` 等
- `https://www.bilibili.com/opus/{id}`、`https://t.bilibili.com/{id}`（动态/图文）
- `https://www.bilibili.com/audio/au{id}`（音乐）
- `https://b23.tv/{code}`、`https://bili2233.cn/{code}`（短链，会跟随重定向）
- 直接输入 BV 号（如 `BV1R6NFzXE1H`）或分享文案

## 流程

代码集中在 `mod.rs`，对外导出 `link` / `api` / `parse` 三个子模块：

1. `link`：解析 BV / av / 动态 / 音频 / 短链，并实现 av ↔ BV 转换
2. `api`：
   - 视频信息：`GET https://api.bilibili.com/x/web-interface/view/detail?bvid=...`
   - 播放地址：`GET https://api.bilibili.com/x/player/playurl`（`qn=127`，并发请求 `fnval=1` durl 与 `fnval=4048` DASH）
   - 动态/图文：`GET https://api.bilibili.com/x/polymer/web-dynamic/v1/opus/detail`（带匿名 buvid3/buvid4）
   - 音乐：`song/info` + `audio/music-service-c/web/url`
   - 匿名 buvid 从 `x/frontend/finger/spi` 获取；可选附带用户 Cookie
3. `parse`：
   - 视频：按 `?p=` 选择分 P 的 `cid` / 时长 / 分辨率；同时请求 `durl`（`fnval=1`）和 `DASH`（`fnval=4048`），`qn=127`，自动选择最高画质
     - 无 Cookie 时通常 durl 720P 高于 DASH 480P → 下单个 MP4
     - 有 Cookie 且 DASH 画质更高（如 1080P+/4K）时 → 下载最高视频流 + 最高音频流，用 ffmpeg 合并为 MP4
   - 图文：解析新版 `modules` 段落（文本 + 图片 + Live Photo），兼容旧版 `module_dynamic`
   - 音乐：取 `cdns[0]` 主地址，其余作为备用地址
   - 媒体域名白名单：`*.bilivideo.com`、`*.bilivideo.cn`、`*.hdslb.com`、`*.biliimg.com`、`*.akamaized.net`

## 下载

- 视频/音频 CDN 必须带 `Referer: https://www.bilibili.com/`，已在下载请求头中配置
- 视频 CDN 支持 Range，大文件自动分片
- DASH 模式需要本机安装 `ffmpeg`（`nix develop` 已包含），合并完成后自动清理临时流文件

## 测试链接

- 视频：<https://www.bilibili.com/video/BV1R6NFzXE1H>
- 动态/图文：<https://www.bilibili.com/opus/1283104301977174032>
- 音乐：<https://www.bilibili.com/audio/au2854883>
- 其他形式：
  - <https://m.bilibili.com/video/BV1R6NFzXE1H>
  - <https://www.bilibili.com/video/av116203896969970>

## 测试

```bash
cargo test --test bilibili_parse
cargo test --test bilibili_live -- --ignored
```
