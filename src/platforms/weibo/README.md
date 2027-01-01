# 微博解析

## 支持链接

- `https://weibo.com/{uid}/{bid}`
- `https://weibo.com/detail/{id}`
- `https://m.weibo.cn/status/{id}`
- `https://weibo.com/tv/show/{oid}`
- `https://video.weibo.com/show?fid={oid}`
- `https://mapp.api.weibo.cn/fx/...`（短链，会跟随重定向）

## 流程

代码集中在 `mod.rs`，对外导出 `link` / `api` / `parse` 三个子模块：

1. `link`：从分享文案提取链接并规范化为 `Status` / `Tv` / `Short`
2. `api`：自动获取匿名访客 Cookie（`genvisitor` → `incarnate`），请求：
   - 图文/视频：`GET https://weibo.com/ajax/statuses/show?id={id}&isGetLongText=true`
   - 微博 TV：`POST https://weibo.com/tv/api/component`
3. `parse`：解析响应为统一的 `Post` / `MediaItem`
   - 图文：`pic_infos`（按 `pic_ids` 顺序），支持 pic / gif / livephoto
   - 混合：`mix_media_info.items`
   - 视频：`page_info.media_info.playback_list`，`mp4_hd_url` / `mp4_sd_url` 作为备用链接
   - 转发：自身没有媒体时回退到 `retweeted_status`
   - 媒体 URL 统一升级 HTTPS，并限制在 `*.sinaimg.cn`、`*.weibocdn.com`、`video.weibo.com` 域名

## 下载请求头

下载媒体时携带 `Referer: https://weibo.com/`、`Origin: https://weibo.com` 和浏览器 UA。

## 测试链接

以下均来自用户 [2247657845](https://weibo.com/u/2247657845)：

- 纯文字：<https://weibo.com/2247657845/Pm3fIz5JV>
- 单图：<https://weibo.com/2247657845/QpZxznQPp>
- 多图：<https://weibo.com/2247657845/RxXcJu4Fb>
- 普通视频：<https://weibo.com/2247657845/Ry1Fm7hzI>
- 微博 TV：<https://weibo.com/tv/show/1034:5380919452958736>
- 混合媒体：<https://weibo.com/2247657845/RxzPN78RO>
- Live Photo：<https://weibo.com/2247657845/N0sbXoPXb>
- 转发图片：<https://weibo.com/2247657845/Pv8d654aE>
- 转发视频：<https://weibo.com/2247657845/PwdVL4xto>
- 长文：<https://weibo.com/2247657845/Rn5Nmvq62>

## 测试

```bash
cargo test --test weibo_parse
cargo test --test weibo_live -- --ignored
```
