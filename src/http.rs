use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue as Hv, LOCATION};
use reqwest::{Client, Proxy, RequestBuilder, Response, StatusCode, redirect::Policy};
use url::Url;

use crate::{Error, Result};

pub const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
pub(crate) const MAX_API_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const HTML_ACCEPT: &str =
    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";

#[derive(Debug, Clone)]
pub struct DownloadIdentity {
    pub origin: Option<String>,
    pub referer: Option<String>,
    pub user_agent: String,
}
impl DownloadIdentity {
    pub(crate) fn site(o: &str) -> Self {
        Self {
            origin: Some(o.into()),
            referer: Some(format!("{o}/")),
            ..Self::default()
        }
    }
}
impl Default for DownloadIdentity {
    fn default() -> Self {
        Self {
            origin: None,
            referer: None,
            user_agent: BROWSER_USER_AGENT.into(),
        }
    }
}

fn builder(proxy: Option<&str>) -> Result<reqwest::ClientBuilder> {
    let mut b = Client::builder()
        .user_agent(BROWSER_USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .tcp_nodelay(true)
        .pool_max_idle_per_host(16);
    if let Some(p) = proxy.map(str::trim).filter(|v| !v.is_empty()) {
        b = b.proxy(Proxy::all(p).map_err(|e| Error::Config(format!("代理地址无效: {e}")))?);
    }
    Ok(b)
}

pub fn api_client(proxy: Option<String>) -> Result<Client> {
    static CACHE: OnceLock<RwLock<HashMap<Option<String>, Client>>> = OnceLock::new();
    let key = proxy
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(g) = cache.read()
        && let Some(c) = g.get(&key)
    {
        return Ok(c.clone());
    }
    let b = builder(key.as_deref())?
        .redirect(Policy::none())
        .timeout(Duration::from_secs(30));
    let c = b
        .build()
        .map_err(|e| Error::Network(format!("初始化 HTTP 客户端失败: {e}")))?;
    if let Ok(mut g) = cache.write() {
        g.insert(key, c.clone());
    }
    Ok(c)
}

pub fn download_client(
    proxy: Option<String>,
    id: &DownloadIdentity,
    allow: impl Fn(&str) -> bool + Send + Sync + 'static,
) -> Result<Client> {
    let mut h = HeaderMap::new();
    let hdrs = [
        ("accept", Some("*/*"), ""),
        ("accept-encoding", Some("identity"), ""),
        (
            "user-agent",
            Some(id.user_agent.as_str()),
            "无效的 User-Agent",
        ),
        ("origin", id.origin.as_deref(), "无效的 Origin 请求头"),
        ("referer", id.referer.as_deref(), "无效的 Referer 请求头"),
    ];
    for (k, val, msg) in hdrs {
        if let Some(v) = val {
            let hv = Hv::from_str(v).map_err(|_| Error::Config(msg.into()))?;
            h.insert(HeaderName::from_static(k), hv);
        }
    }
    let pol = Policy::custom(move |a| {
        if a.previous().len() >= 5 {
            a.error("重定向次数过多")
        } else if a.url().scheme() == "https" && a.url().host_str().is_some_and(&allow) {
            a.follow()
        } else {
            a.error("重定向目标不在允许的主机列表中")
        }
    });
    let b = builder(proxy.as_deref())?.default_headers(h).redirect(pol);
    b.build()
        .map_err(|e| Error::Network(format!("初始化下载客户端失败: {e}")))
}

pub(crate) fn with_headers(
    mut r: RequestBuilder,
    hdrs: &[(&str, &str)],
    ck: Option<&str>,
) -> RequestBuilder {
    for &(k, v) in hdrs {
        r = r.header(k, v);
    }
    if let Some(c) = ck {
        r.header("cookie", c)
    } else {
        r
    }
}

pub(crate) async fn send_limited(r: RequestBuilder, unauth_login: bool) -> Result<Vec<u8>> {
    let resp = r.send().await.map_err(map_network_error)?;
    map_status(resp.status(), unauth_login)?;
    read_limited(resp, MAX_API_BYTES).await
}

pub(crate) async fn read_limited(mut resp: Response, limit: usize) -> Result<Vec<u8>> {
    if resp.content_length().is_some_and(|n| n > limit as u64) {
        return Err(Error::UpstreamChanged);
    }
    let mut bytes = Vec::with_capacity(resp.content_length().map_or(0, |n| n as usize).min(limit));
    while let Some(c) = resp.chunk().await.map_err(map_network_error)? {
        if bytes.len() + c.len() > limit {
            return Err(Error::UpstreamChanged);
        }
        bytes.extend_from_slice(&c);
    }
    Ok(bytes)
}

pub(crate) fn map_status(s: StatusCode, unauth_login: bool) -> Result<()> {
    match s.as_u16() {
        200..=299 => Ok(()),
        404 | 410 => Err(Error::NotFound),
        401 if unauth_login => Err(Error::LoginRequired),
        403 | 412 | 418 | 429 => Err(Error::RateLimited),
        300..=399 => Err(Error::UpstreamChanged),
        n => Err(Error::Network(format!("上游返回 HTTP {n}"))),
    }
}

pub(crate) fn map_network_error(e: reqwest::Error) -> Error {
    Error::Network(if e.is_timeout() {
        "请求超时".into()
    } else {
        e.without_url().to_string()
    })
}

pub(crate) async fn follow_redirects(
    mut cur: Url,
    max_hops: usize,
    allow: fn(&str) -> bool,
    mut build: impl FnMut(Url) -> RequestBuilder,
) -> Result<(Url, Response)> {
    for _ in 0..=max_hops {
        let resp = build(cur.clone()).send().await.map_err(map_network_error)?;
        if resp.status().is_redirection() {
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(Error::UpstreamChanged)?;
            let mut next = cur.join(loc).map_err(|_| Error::UpstreamChanged)?;
            if !next.host_str().is_some_and(allow) {
                return Err(Error::UpstreamChanged);
            }
            next.set_fragment(None);
            cur = next;
            continue;
        }
        map_status(resp.status(), false)?;
        return Ok((cur, resp));
    }
    Err(Error::UpstreamChanged)
}
