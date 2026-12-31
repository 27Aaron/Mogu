use std::{
    fs::File as StdFile,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use reqwest::{
    Client, Response, StatusCode,
    header::{CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE},
};
use serde::Serialize;
use tokio::{fs, sync::Semaphore, task::JoinSet};
use url::Url;

use crate::{
    error::{Error, Result},
    http,
    model::{MediaKind, Post},
    platforms::Platform,
};

pub const MIN_SPLIT_SIZE: u64 = 10 * 1024 * 1024;
pub const MAX_RETRIES: usize = 3;
const WRITE_BUF: usize = 1024 * 1024;
const EXTS: &str = "jpg jpeg png webp gif mp4 mov webm m4v m4a mp3 aac ogg wav flac";

pub trait Progress: Send + Sync {
    fn on_file_start(&self, index: usize, total: usize, label: &str, total_bytes: Option<u64>);
    fn on_bytes(&self, index: usize, downloaded: u64, total_bytes: Option<u64>);
    fn on_file_finish(&self, index: usize);
}

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub output_dir: PathBuf,
    pub proxy: Option<String>,
    pub connections: usize,
    pub concurrency: usize,
    pub save_metadata: bool,
}
impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            output_dir: "downloads".into(),
            proxy: None,
            connections: 4,
            concurrency: 4,
            save_metadata: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadedFile {
    pub path: PathBuf,
    #[serde(rename = "type")]
    pub kind: MediaKind,
    pub width: u32,
    pub height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadResult {
    pub output_dir: PathBuf,
    pub media: Vec<DownloadedFile>,
}

enum Fail {
    Retry(String),
    Fatal(String),
    Single,
}
type ARes<T = ()> = std::result::Result<T, Fail>;
type FirstPlan = (Option<(u64, u64)>, Option<u64>);
type Task = (usize, String, Vec<String>);
type Plan = (
    Vec<Task>,
    Vec<DownloadedFile>,
    Vec<(PathBuf, PathBuf, PathBuf)>,
);

struct Job {
    client: Client,
    url: Url,
    file: Arc<StdFile>,
    total: Option<u64>,
    dl: AtomicU64,
    ranges: Vec<(u64, u64)>,
    next: AtomicUsize,
    prog: Option<Arc<dyn Progress>>,
    idx: usize,
}

impl Job {
    fn report(&self, n: u64) {
        if let Some(p) = &self.prog {
            p.on_bytes(self.idx, n, self.total);
        }
    }

    async fn stream_at(&self, mut r: Response, mut off: u64, got: &mut u64) -> ARes {
        let mut buf = Vec::with_capacity(self.total.map_or(65536, |n| (n as usize).min(WRITE_BUF)));
        while let Some(c) = r.chunk().await.map_err(net_err)? {
            let n = c.len() as u64;
            *got += n;
            self.report(self.dl.fetch_add(n, Ordering::Relaxed) + n);
            buf.extend_from_slice(&c);
            if buf.len() >= WRITE_BUF {
                let (f, len) = (Arc::clone(&self.file), buf.len() as u64);
                buf = run_io("写入文件失败", move || {
                    write_all_at(&f, &buf, off)?;
                    buf.clear();
                    Ok(buf)
                })
                .await?;
                off += len;
            }
        }
        if !buf.is_empty() {
            let f = Arc::clone(&self.file);
            run_io("写入文件失败", move || write_all_at(&f, &buf, off)).await?;
        }
        Ok(())
    }

    async fn drain(&self) -> ARes {
        let total = self.total.unwrap_or(0);
        while let Some(&(s, e)) = self.ranges.get(self.next.fetch_add(1, Ordering::Relaxed)) {
            for att in 0..=MAX_RETRIES {
                let mut got = 0;
                let res = async {
                    let req = self
                        .client
                        .get(self.url.as_str())
                        .header("accept-encoding", "identity");
                    let r = req
                        .header("range", format!("bytes={s}-{e}"))
                        .send()
                        .await
                        .map_err(net_err)?;
                    match r.status() {
                        StatusCode::PARTIAL_CONTENT if !non_identity(&r) => {}
                        StatusCode::OK | StatusCode::PARTIAL_CONTENT => return Err(Fail::Single),
                        st => return Err(status_err(st)),
                    }
                    match parse_content_range(hdr(&r, CONTENT_RANGE).unwrap_or("")) {
                        Some((Some(a), Some(b), Some(t))) if a == s && b == e && t == total => {}
                        None => return Err(Fail::Retry("分片响应缺少 Content-Range".into())),
                        _ => return Err(Fail::Retry("分片范围不匹配".into())),
                    }
                    self.stream_at(r, s, &mut got).await?;
                    let exp = e - s + 1;
                    (got == exp).then_some(()).ok_or_else(|| {
                        Fail::Retry(format!("分片大小不匹配: 期望 {exp} 字节，实际 {got} 字节"))
                    })
                }
                .await;
                match res {
                    Ok(()) => break,
                    Err(e @ (Fail::Single | Fail::Fatal(_))) => return Err(e),
                    Err(Fail::Retry(m)) => {
                        if got > 0 {
                            self.report(
                                self.dl
                                    .fetch_sub(got, Ordering::Relaxed)
                                    .saturating_sub(got),
                            );
                        }
                        if att == MAX_RETRIES {
                            return Err(Fail::Retry(m));
                        }
                        tokio::time::sleep(Duration::from_secs(1 << att)).await;
                    }
                }
            }
        }
        Ok(())
    }
}

pub async fn download_post(
    post: &Post,
    platform: Arc<dyn Platform>,
    opts: &DownloadOptions,
    prog: Option<Arc<dyn Progress>>,
) -> Result<DownloadResult> {
    if post.media.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let (allow, id) = (Arc::clone(&platform), platform.download_identity());
    let client = http::download_client(opts.proxy.clone(), &id, move |h| allow.is_media_host(h))?;
    let base = post.name();
    let mut dir = opts.output_dir.join(&base);
    for n in 2usize.. {
        if !dir.exists() {
            break;
        }
        dir = opts.output_dir.join(format!("{base}_{n}"));
    }
    fs::create_dir_all(&dir)
        .await
        .map_err(|source| Error::Storage {
            path: dir.clone(),
            source,
        })?;
    let res: Result<Vec<DownloadedFile>> = async {
        if opts.save_metadata {
            let path = dir.join("metadata.json");
            fs::write(&path, serde_json::to_string_pretty(post)?)
                .await
                .map_err(|source| Error::Storage { path, source })?;
        }
        let (tasks, media, merges_plan) = plan_post(post, &dir);
        let (total, conns, sem) = (
            tasks.len(),
            opts.connections.max(1),
            Arc::new(Semaphore::new(opts.concurrency.max(1))),
        );
        let mut set = JoinSet::new();
        for (idx, name, urls) in tasks {
            let (sem, c, dest, p) = (
                Arc::clone(&sem),
                client.clone(),
                dir.join(&name),
                prog.clone(),
            );
            set.spawn(async move {
                let _g = sem
                    .acquire_owned()
                    .await
                    .map_err(|_| Error::Download("下载任务已取消".into()))?;
                if let Some(pr) = &p {
                    pr.on_file_start(idx, total, &name, None);
                }
                let mut last = None;
                for raw in &urls {
                    let Ok(url) = Url::parse(raw) else {
                        last = Some(Error::Download("无效的下载链接".into()));
                        continue;
                    };
                    match download_url(&c, &url, &dest, conns, p.clone(), idx).await {
                        Ok(()) => {
                            if let Some(pr) = &p {
                                pr.on_file_finish(idx);
                            }
                            return Ok(());
                        }
                        Err(e) => last = Some(e),
                    }
                }
                if let Some(pr) = &p {
                    pr.on_file_finish(idx);
                }
                let msg = last.map_or_else(|| "没有可用的下载地址".into(), |e| e.to_string());
                Err(Error::Download(format!(
                    "{msg}（已尝试 {} 个地址）",
                    urls.len()
                )))
            });
        }
        join_all(&mut set, |e| Error::Download(format!("下载任务异常: {e}"))).await?;
        let mut merges = JoinSet::new();
        for (v, a, out) in merges_plan {
            merges.spawn(async move {
                merge_av(&v, &a, &out).await?;
                let _ = (fs::remove_file(&v).await, fs::remove_file(&a).await);
                Ok::<(), Error>(())
            });
        }
        join_all(&mut merges, |e| {
            Error::Download(format!("合并任务异常: {e}"))
        })
        .await?;
        Ok(media)
    }
    .await;
    match res {
        Ok(media) => Ok(DownloadResult {
            output_dir: dir,
            media,
        }),
        Err(e) => {
            let _ = fs::remove_dir_all(&dir).await;
            Err(e)
        }
    }
}

fn plan_post(post: &Post, dir: &Path) -> Plan {
    let (name, multi) = (post.name(), post.media.len() > 1);
    let (mut tasks, mut files, mut merges) =
        (Vec::new(), Vec::with_capacity(post.media.len()), Vec::new());
    for (i, m) in post.media.iter().enumerate() {
        let stem = if multi {
            format!("{:03}_{name}", i + 1)
        } else {
            name.clone()
        };
        let mut add = |f: String, u: &str, b: &[String]| {
            let mut urls = vec![u.to_owned()];
            for x in b {
                if !urls.contains(x) {
                    urls.push(x.clone());
                }
            }
            tasks.push((tasks.len(), f, urls));
        };
        let (path, video_path) = if m.kind == MediaKind::LivePhoto {
            let img = format!("{stem}.{}", ext_for(&m.url, "jpg"));
            add(img.clone(), &m.url, &m.backup_urls);
            let vp = m.video_url.as_deref().map(|v| {
                let vf = format!("{stem}_video.{}", ext_for(v, "mp4"));
                add(vf.clone(), v, &[]);
                dir.join(vf)
            });
            (dir.join(img), vp)
        } else if m.kind == MediaKind::Video
            && let Some(a) = &m.audio_url
        {
            let (vf, af, out) = (
                format!(".{stem}.video.m4s"),
                format!(".{stem}.audio.m4a"),
                dir.join(format!("{stem}.mp4")),
            );
            add(vf.clone(), &m.url, &m.backup_urls);
            add(af.clone(), a, &m.audio_backup_urls);
            merges.push((dir.join(vf), dir.join(af), out.clone()));
            (out, None)
        } else {
            let def = match m.kind {
                MediaKind::Image => "jpg",
                MediaKind::Audio => "m4a",
                _ => "mp4",
            };
            let f = format!("{stem}.{}", ext_for(&m.url, def));
            add(f.clone(), &m.url, &m.backup_urls);
            (dir.join(f), None)
        };
        files.push(DownloadedFile {
            path,
            kind: m.kind,
            width: m.width,
            height: m.height,
            duration: m.duration,
            video_path,
        });
    }
    (tasks, files, merges)
}

async fn download_url(
    c: &Client,
    url: &Url,
    dest: &Path,
    conns: usize,
    prog: Option<Arc<dyn Progress>>,
    idx: usize,
) -> Result<()> {
    let (mut range, mut last) = (conns > 1, None);
    for att in 0..=MAX_RETRIES {
        match attempt(c, url, dest, conns, range, prog.clone(), idx).await {
            Ok(()) => return Ok(()),
            Err(Fail::Single) => range = false,
            Err(Fail::Fatal(m)) => return Err(Error::Download(m)),
            Err(Fail::Retry(m)) => {
                last = Some(m);
                if att < MAX_RETRIES {
                    tokio::time::sleep(Duration::from_secs(1 << att)).await;
                }
            }
        }
    }
    Err(Error::Download(format!(
        "达到最大重试次数: {}",
        last.unwrap_or_default()
    )))
}

async fn attempt(
    c: &Client,
    url: &Url,
    dest: &Path,
    conns: usize,
    range: bool,
    prog: Option<Arc<dyn Progress>>,
    idx: usize,
) -> ARes {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut req = c.get(url.as_str()).header("accept-encoding", "identity");
    if range {
        req = req.header("range", format!("bytes=0-{}", MIN_SPLIT_SIZE - 1));
    }
    let resp = req.send().await.map_err(net_err)?;
    let (split, exp) = classify_first(&resp, range)?;
    if let Some(p) = &prog {
        p.on_bytes(idx, 0, exp);
    }
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download");
    let temp = dest.with_file_name(format!(
        ".{name}.{}.{}.part",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    if split.is_none() && exp.is_some_and(|n| n <= WRITE_BUF as u64) {
        let data = resp.bytes().await.map_err(net_err)?;
        let (got, e) = (data.len() as u64, exp.unwrap());
        if got != e {
            return Err(Fail::Retry(format!(
                "下载不完整: 期望 {e} 字节，实际 {got} 字节"
            )));
        }
        if let Some(p) = &prog {
            p.on_bytes(idx, got, exp);
        }
        let d = dest.to_path_buf();
        return run_io("保存文件失败", move || {
            StdFile::create(&temp)?.write_all(&data)?;
            std::fs::rename(&temp, &d).inspect_err(|_| {
                let _ = std::fs::remove_file(&temp);
            })
        })
        .await;
    }
    let (prealloc, t2) = (split.map(|(_, t)| t), temp.clone());
    let file = run_io("无法创建临时文件", move || {
        let f = StdFile::create(&t2)?;
        if let Some(len) = prealloc {
            f.set_len(len)?;
        }
        Ok(Arc::new(f))
    })
    .await?;
    let ranges = split.map_or_else(Vec::new, |(fe, tot)| remaining_ranges(fe + 1, tot, conns));
    let job = Arc::new(Job {
        client: c.clone(),
        url: url.clone(),
        file,
        total: exp,
        dl: AtomicU64::new(0),
        ranges,
        next: AtomicUsize::new(0),
        prog,
        idx,
    });
    let res = if let Some((fe, tot)) = split {
        let mut set = JoinSet::new();
        let j0 = Arc::clone(&job);
        set.spawn(async move {
            let mut got = 0;
            j0.stream_at(resp, 0, &mut got).await?;
            if got != fe + 1 {
                return Err(Fail::Retry(format!(
                    "分片大小不匹配: 期望 {} 字节，实际 {got} 字节",
                    fe + 1
                )));
            }
            j0.drain().await
        });
        for _ in 0..conns.saturating_sub(1).min(job.ranges.len()) {
            let j = Arc::clone(&job);
            set.spawn(async move { j.drain().await });
        }
        join_all(&mut set, |e| Fail::Retry(format!("分片任务异常: {e}"))).await?;
        let got = job.dl.load(Ordering::Relaxed);
        (got == tot)
            .then_some(())
            .ok_or_else(|| Fail::Retry(format!("文件大小不匹配: 期望 {tot} 字节，实际 {got} 字节")))
    } else {
        let mut got = 0;
        job.stream_at(resp, 0, &mut got).await?;
        match exp {
            Some(e) if got != e => Err(Fail::Retry(format!(
                "下载不完整: 期望 {e} 字节，实际 {got} 字节"
            ))),
            _ => Ok(()),
        }
    };
    drop(job);
    if res.is_err() {
        let _ = fs::remove_file(&temp).await;
        return res;
    }
    fs::rename(&temp, dest).await.map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        Fail::Fatal(format!("保存文件失败: {e}"))
    })
}

fn classify_first(r: &Response, range: bool) -> ARes<FirstPlan> {
    let len = || {
        (!non_identity(r))
            .then(|| hdr(r, CONTENT_LENGTH)?.trim().parse().ok())
            .flatten()
    };
    if !range {
        return if r.status().is_success() {
            Ok((None, len()))
        } else {
            Err(status_err(r.status()))
        };
    }
    match r.status() {
        StatusCode::OK => Ok((None, len())),
        StatusCode::PARTIAL_CONTENT if !non_identity(r) => {
            match parse_content_range(hdr(r, CONTENT_RANGE).unwrap_or("")) {
                Some((Some(0), Some(e), Some(t))) if t > 0 && e < t => {
                    Ok(((e + 1 < t).then_some((e, t)), Some(t)))
                }
                _ => Err(Fail::Single),
            }
        }
        StatusCode::RANGE_NOT_SATISFIABLE | StatusCode::PARTIAL_CONTENT => Err(Fail::Single),
        s => Err(status_err(s)),
    }
}

async fn join_all<E: 'static>(
    set: &mut JoinSet<std::result::Result<(), E>>,
    on_err: impl Fn(tokio::task::JoinError) -> E,
) -> std::result::Result<(), E> {
    while let Some(res) = set.join_next().await {
        let err = match res {
            Ok(Ok(())) => continue,
            Ok(Err(e)) => e,
            Err(e) => on_err(e),
        };
        set.abort_all();
        while set.join_next().await.is_some() {}
        return Err(err);
    }
    Ok(())
}

async fn merge_av(v: &Path, a: &Path, out: &Path) -> Result<()> {
    let mut cmd = tokio::process::Command::new("ffmpeg");
    let st = cmd
        .args(["-y", "-v", "error", "-i"])
        .arg(v)
        .arg("-i")
        .arg(a)
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(out)
        .status()
        .await
        .map_err(|e| Error::Download(format!("启动 ffmpeg 失败: {e}")))?;
    st.success()
        .then_some(())
        .ok_or_else(|| Error::Download(format!("ffmpeg 合并音视频失败 (exit {st})")))
}

async fn run_io<T: Send + 'static>(
    msg: &'static str,
    f: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> ARes<T> {
    let map = |e: &dyn std::fmt::Display| Fail::Fatal(format!("{msg}: {e}"));
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| map(&e))?
        .map_err(|e| map(&e))
}

#[cfg(unix)]
fn write_all_at(file: &StdFile, data: &[u8], off: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, data, off)
}
#[cfg(windows)]
fn write_all_at(file: &StdFile, mut data: &[u8], mut off: u64) -> std::io::Result<()> {
    while !data.is_empty() {
        let n = std::os::windows::fs::FileExt::seek_write(file, data, off)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "write zero",
            ));
        }
        (data, off) = (&data[n..], off + n as u64);
    }
    Ok(())
}

fn remaining_ranges(start: u64, total: u64, conns: usize) -> Vec<(u64, u64)> {
    if start >= total {
        return Vec::new();
    }
    let rem = total - start;
    let chunks = (conns * 2)
        .saturating_sub(1)
        .max(1)
        .min(rem.div_ceil(MIN_SPLIT_SIZE).max(1) as usize);
    let step = rem.div_ceil(chunks as u64);
    let (mut out, mut pos) = (Vec::with_capacity(chunks), start);
    while pos < total {
        let end = (pos + step - 1).min(total - 1);
        out.push((pos, end));
        pos = end + 1;
    }
    out
}

fn net_err(e: reqwest::Error) -> Fail {
    Fail::Retry(if e.is_timeout() {
        "网络超时".into()
    } else {
        format!("网络错误: {}", e.without_url())
    })
}
fn status_err(s: StatusCode) -> Fail {
    let m = format!("HTTP {}", s.as_u16());
    if s == StatusCode::TOO_MANY_REQUESTS || s.is_server_error() {
        Fail::Retry(m)
    } else {
        Fail::Fatal(m)
    }
}
fn hdr(r: &Response, name: reqwest::header::HeaderName) -> Option<&str> {
    r.headers().get(name)?.to_str().ok()
}
fn non_identity(r: &Response) -> bool {
    hdr(r, CONTENT_ENCODING)
        .is_some_and(|v| !v.trim().is_empty() && !v.trim().eq_ignore_ascii_case("identity"))
}
fn ext_for(raw: &str, def: &str) -> String {
    Url::parse(raw)
        .ok()
        .and_then(|u| {
            Path::new(u.path())
                .extension()?
                .to_str()
                .map(str::to_ascii_lowercase)
        })
        .filter(|e| EXTS.split_ascii_whitespace().any(|a| a == e))
        .unwrap_or_else(|| def.to_owned())
}
fn parse_content_range(h: &str) -> Option<(Option<u64>, Option<u64>, Option<u64>)> {
    let t = h.trim();
    if t.len() < 6
        || !t[..5].eq_ignore_ascii_case("bytes")
        || !t.as_bytes()[5].is_ascii_whitespace()
    {
        return None;
    }
    let (r, tot) = t[6..].trim_start().split_once('/')?;
    let (s, e) = if r == "*" {
        (None, None)
    } else {
        let (a, b) = r.split_once('-')?;
        (Some(a.parse().ok()?), Some(b.parse().ok()?))
    };
    Some((s, e, (tot != "*").then(|| tot.parse()).transpose().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MediaItem, PlatformId};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn check_dl(len: usize, honor_range: bool) {
        let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (addr, pay) = (l.local_addr().unwrap(), Arc::new(data.clone()));
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let d = Arc::clone(&pay);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let rng = req.lines().skip(1).find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        let (a, b) = k
                            .eq_ignore_ascii_case("range")
                            .then(|| v.trim().strip_prefix("bytes=")?.split_once('-'))
                            .flatten()?;
                        Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))
                    });
                    let (hdr, body) = if honor_range && let Some((a, b)) = rng {
                        let b = b.min(d.len().saturating_sub(1));
                        (
                            format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {a}-{b}/{}\r\nConnection: close\r\n\r\n",
                                b - a + 1,
                                d.len()
                            ),
                            &d[a..=b],
                        )
                    } else {
                        (
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                d.len()
                            ),
                            d.as_slice(),
                        )
                    };
                    let _ = (s.write_all(hdr.as_bytes()).await, s.write_all(body).await);
                });
            }
        });
        let (dir, c) = (
            tempfile::tempdir().unwrap(),
            Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
        );
        let dest = dir.path().join("out.bin");
        download_url(
            &c,
            &Url::parse(&format!("http://{addr}/out.bin")).unwrap(),
            &dest,
            4,
            None,
            0,
        )
        .await
        .unwrap();
        srv.abort();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
    }

    #[tokio::test]
    async fn downloads_and_merges() {
        check_dl(4096, true).await;
        check_dl((MIN_SPLIT_SIZE + 1024 * 1024) as usize, true).await;
        check_dl(16384, false).await;
        let d = tempfile::tempdir().unwrap();
        let (v, a, o) = (
            d.path().join("v.m4s"),
            d.path().join("a.m4a"),
            d.path().join("o.mp4"),
        );
        for (args, out) in [
            (
                "-y -v error -f lavfi -i testsrc=size=64x64:rate=10 -t 1 -c:v mpeg4 -an -f mp4",
                &v,
            ),
            (
                "-y -v error -f lavfi -i sine=frequency=440 -t 1 -c:a aac",
                &a,
            ),
        ] {
            assert!(
                tokio::process::Command::new("ffmpeg")
                    .args(args.split_whitespace())
                    .arg(out)
                    .status()
                    .await
                    .unwrap()
                    .success()
            );
        }
        merge_av(&v, &a, &o).await.unwrap();
        assert!(std::fs::metadata(&o).unwrap().len() > 1000);
    }

    #[test]
    fn helpers_and_plans() {
        for (s, exp) in [
            ("bytes 0-0/12345", Some((Some(0), Some(0), Some(12345)))),
            ("bytes 100-199/*", Some((Some(100), Some(199), None))),
            ("bytes */500", Some((None, None, Some(500)))),
            ("garbage", None),
        ] {
            assert_eq!(parse_content_range(s), exp);
        }
        let (m, mb) = (MIN_SPLIT_SIZE, 1024 * 1024);
        let p = remaining_ranges(m, 40 * mb, 4);
        assert_eq!((p.len(), p[0], p[2].1), (3, (m, 20 * mb - 1), 40 * mb - 1));
        assert_eq!(remaining_ranges(m, 15 * mb, 4), [(m, 15 * mb - 1)]);
        assert!(remaining_ranges(m, m, 4).is_empty());
        for (u, d, e) in [
            ("https://wx1.sinaimg.cn/large/a.PNG", "jpg", "png"),
            ("https://f.video.weibocdn.com/video.mp4", "jpg", "mp4"),
            ("https://g.us.sinaimg.cn/gif.mp4", "gif", "mp4"),
            ("https://f.video.weibocdn.com/noext", "mp4", "mp4"),
        ] {
            assert_eq!(ext_for(u, d), e);
        }
        let imgs = vec![
            MediaItem::image("https://wx1.sinaimg.cn/large/a.jpg".into(), None, 10, 20),
            MediaItem::image("https://wx1.sinaimg.cn/large/b.jpg".into(), None, 10, 20),
        ];
        let mut post = Post::build(
            PlatformId::Weibo,
            "RxXcJu4Fb".into(),
            "".into(),
            "".into(),
            None,
            imgs,
        );
        post.title = "标题".into();
        let (t, _, _) = plan_post(&post, Path::new("/tmp"));
        assert_eq!(
            (t.len(), t[0].1.as_str(), t[1].1.as_str()),
            (2, "001_标题.jpg", "002_标题.jpg")
        );
        let mut mv = MediaItem::video(
            "https://a.bilivideo.com/v.m4s".into(),
            None,
            3840,
            2160,
            Some(10.0),
            vec![],
        );
        mv.audio_url = Some("https://a.bilivideo.com/a.m4a".into());
        mv.audio_backup_urls = vec!["https://b.bilivideo.com/a.m4a".into()];
        let mut dp = Post::build(
            PlatformId::Bilibili,
            "BV1R6NFzXE1H".into(),
            "".into(),
            "".into(),
            None,
            vec![mv],
        );
        dp.title = "DASH 测试".into();
        let (dt, df, dm) = plan_post(&dp, Path::new("/tmp"));
        assert_eq!((dt.len(), dm.len()), (2, 1));
        assert_eq!(
            (dt[0].1.as_str(), dt[1].1.as_str()),
            (".DASH-测试.video.m4s", ".DASH-测试.audio.m4a")
        );
        assert_eq!(df[0].path.to_str(), Some("/tmp/DASH-测试.mp4"));
        assert_eq!(dt[1].2[1], "https://b.bilivideo.com/a.m4a");
    }
}
