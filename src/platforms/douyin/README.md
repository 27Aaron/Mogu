# 抖音解析

## 支持链接

- `https://www.douyin.com/video/{id}`
- `https://www.douyin.com/note/{id}`
- `https://www.iesdouyin.com/share/video/{id}/`
- `https://www.iesdouyin.com/share/note/{id}/`
- `https://www.douyin.com/discover?modal_id={id}`（以及其他带 `modal_id` 的页面链接）
- `https://v.douyin.com/{code}/`（短链，会跟随重定向）
- 分享文案中包含上述链接也可以直接提取

## 流程

代码集中在 `mod.rs`，对外导出 `link` / `api` / `parse` 三个子模块：

1. `link`：提取链接、校验域名与路径，规范化为 `https://www.douyin.com/video/{id}` 或 `/note/{id}`
2. `api`：
   - 短链 `v.douyin.com` 手动跟随重定向，限制跳数和目标域名
   - 请求移动端分享页 `https://www.iesdouyin.com/share/{video|note}/{id}/`，页面 HTML 内嵌 `window._ROUTER_DATA`
   - 无需登录；如果保存了 Cookie 也可以附带
3. `parse`：从 `_ROUTER_DATA.loaderData.*.videoInfoRes.item_list[0]` 解析
   - 图文：`images`（兼容 `image_post_info.images`），支持多图与 Live Photo（`image.video`）
   - 视频：`video.play_addr.uri` 作为 `video_id`，`default`（原画/最高画质）作为主地址，`1080p / 720p / 540p / 480p` 依次作为备用链接
   - 封面、图片走 `*.douyinpic.com`，视频跳转到 `*.douyinvod.com`
   - `filter_list` 命中时返回内容不可用提示

## 下载

- 视频下载使用无水印 `play` 接口（不是 `playwm`）
- 视频 CDN 支持 Range，大文件自动分片
- 下载器直接通过首片 `GET Range` 探测并拉取首块数据；若 CDN 不支持 Range，则自动回退到单连接 `GET`

## 测试链接

- 视频：<https://www.douyin.com/video/7615533976798727464>
- 单图图文：<https://www.douyin.com/note/7573703172079212729>
- 多图图文（7 图）：<https://www.douyin.com/note/7189938284573887799>
- 其他 URL 形式：
  - <https://www.iesdouyin.com/share/video/7615533976798727464/>
  - <https://www.iesdouyin.com/share/note/7189938284573887799/>
  - <https://www.douyin.com/discover?modal_id=7615533976798727464>

## 测试

```bash
cargo test --test douyin_parse
cargo test --test douyin_live -- --ignored
```
