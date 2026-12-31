use std::time::Duration;

use reqwest::{
    Client, Proxy,
    header::{ACCEPT, ACCEPT_ENCODING, HeaderMap, HeaderValue, ORIGIN, REFERER, USER_AGENT},
    redirect::Policy,
};

use crate::{Error, Result};

pub const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/// Request identity attached to media downloads for a platform.
#[derive(Debug, Clone)]
pub struct DownloadIdentity {
    pub origin: Option<String>,
    pub referer: Option<String>,
    pub user_agent: String,
}

impl Default for DownloadIdentity {
    fn default() -> Self {
        Self {
            origin: None,
            referer: None,
            user_agent: BROWSER_USER_AGENT.to_owned(),
        }
    }
}

fn base_builder(proxy: Option<String>) -> Result<reqwest::ClientBuilder> {
    let mut builder = Client::builder()
        .user_agent(BROWSER_USER_AGENT)
        .connect_timeout(Duration::from_secs(15));

    if let Some(proxy) = proxy
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let proxy = Proxy::all(proxy).map_err(|e| Error::Config(format!("代理地址无效: {e}")))?;
        builder = builder.proxy(proxy);
    }
    Ok(builder)
}

/// HTTP client for JSON/HTML API calls. Redirects are never followed
/// automatically so callers can inspect `Location` and validate hosts.
pub fn api_client(proxy: Option<String>) -> Result<Client> {
    base_builder(proxy)?
        .redirect(Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| Error::Network(format!("初始化 HTTP 客户端失败: {e}")))
}

/// HTTP client for media downloads. Redirects may only stay on hosts accepted
/// by `allow_host`.
pub fn download_client(
    proxy: Option<String>,
    identity: &DownloadIdentity,
    allow_host: impl Fn(&str) -> bool + Send + Sync + 'static,
) -> Result<Client> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    headers.insert(
        USER_AGENT,
        HeaderValue::from_str(&identity.user_agent)
            .map_err(|_| Error::Config("无效的 User-Agent".into()))?,
    );
    if let Some(origin) = &identity.origin {
        let value = HeaderValue::from_str(origin)
            .map_err(|_| Error::Config("无效的 Origin 请求头".into()))?;
        headers.insert(ORIGIN, value);
    }
    if let Some(referer) = &identity.referer {
        let value = HeaderValue::from_str(referer)
            .map_err(|_| Error::Config("无效的 Referer 请求头".into()))?;
        headers.insert(REFERER, value);
    }

    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("重定向次数过多");
        }
        let url = attempt.url();
        let allowed = url.scheme() == "https" && url.host_str().is_some_and(&allow_host);
        if allowed {
            attempt.follow()
        } else {
            attempt.error("重定向目标不在允许的主机列表中")
        }
    });

    base_builder(proxy)?
        .default_headers(headers)
        .redirect(policy)
        .build()
        .map_err(|e| Error::Network(format!("初始化下载客户端失败: {e}")))
}
