use reqwest::{
    Client, RequestBuilder, Response, StatusCode,
    header::{ACCEPT, CONTENT_TYPE, COOKIE, LOCATION, REFERER},
};
use serde_json::Value;
use tokio::sync::RwLock;
use url::Url;

use crate::error::{Error, Result};

use super::link::{self, WeiboRef};

const STATUS_API: &str = "https://weibo.com/ajax/statuses/show";
const TV_API: &str = "https://weibo.com/tv/api/component";
const GENVISITOR_URL: &str = "https://passport.weibo.com/visitor/genvisitor";
const INCARNATE_URL: &str = "https://passport.weibo.com/visitor/visitor";
const VISITOR_REFERER: &str = "https://passport.weibo.com/visitor/visitor";
const PAGE_REFERER: &str = "https://weibo.com/";
const TV_REFERER: &str = "https://weibo.com/tv/home";
const FINGERPRINT: &str = r#"{"os":"1","browser":"Chrome140,0,0,0","fonts":"undefined","screenInfo":"1920*1080*24","plugins":""}"#;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_VISITOR_BYTES: usize = 64 * 1024;
const MAX_SHORT_REDIRECTS: usize = 5;

/// Weibo API access with optional user Cookie and automatic anonymous visitor
/// Cookie bootstrapping.
pub struct WeiboAuth {
    user_cookie: Option<String>,
    visitor: RwLock<Option<String>>,
}

impl WeiboAuth {
    pub fn new(user_cookie: Option<String>) -> Self {
        let user_cookie = user_cookie
            .map(|cookie| normalize_cookie(&cookie))
            .filter(|cookie| !cookie.is_empty());
        Self {
            user_cookie,
            visitor: RwLock::new(None),
        }
    }

    pub async fn fetch_status(&self, client: &Client, id: &str) -> Result<Vec<u8>> {
        let url = Url::parse_with_params(STATUS_API, [("id", id), ("isGetLongText", "true")])
            .map_err(|_| Error::UpstreamChanged)?;
        self.send_with_auth(client, |cookie| {
            client
                .get(url.clone())
                .header(ACCEPT, "application/json, text/plain, */*")
                .header(REFERER, PAGE_REFERER)
                .header(COOKIE, cookie)
        })
        .await
    }

    pub async fn fetch_tv(&self, client: &Client, oid: &str) -> Result<Vec<u8>> {
        let mut url = Url::parse(TV_API).map_err(|_| Error::UpstreamChanged)?;
        url.query_pairs_mut()
            .append_pair("page", &format!("/tv/show/{oid}"));
        let payload = serde_json::json!({ "Component_Play_Playinfo": { "oid": oid } }).to_string();
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("data", &payload)
            .finish();

        self.send_with_auth(client, |cookie| {
            client
                .post(url.clone())
                .header(ACCEPT, "application/json, text/plain, */*")
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(REFERER, TV_REFERER)
                .header(COOKIE, cookie)
                .body(body.clone())
        })
        .await
    }

    async fn send_with_auth<F>(&self, client: &Client, build: F) -> Result<Vec<u8>>
    where
        F: Fn(&str) -> RequestBuilder,
    {
        let mut used_visitor = false;
        let mut cookie = match &self.user_cookie {
            Some(cookie) => cookie.clone(),
            None => {
                used_visitor = true;
                self.visitor_cookie(client, false).await?
            }
        };

        loop {
            let response = build(&cookie).send().await.map_err(map_network_error)?;

            if response.status().is_redirection() {
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                let needs_visitor = location.contains("passport.weibo.com/visitor")
                    || location.contains("passport.weibo.com");
                if needs_visitor && !used_visitor {
                    cookie = self.visitor_cookie(client, true).await?;
                    used_visitor = true;
                    continue;
                }
                return Err(if needs_visitor {
                    Error::LoginRequired
                } else {
                    Error::UpstreamChanged
                });
            }

            map_status(response.status())?;
            let bytes = read_limited(response, MAX_RESPONSE_BYTES).await?;
            if payload_needs_auth(&bytes) {
                if !used_visitor {
                    cookie = self.visitor_cookie(client, true).await?;
                    used_visitor = true;
                    continue;
                }
                return Err(if payload_is_login_required(&bytes) {
                    Error::LoginRequired
                } else {
                    Error::UpstreamChanged
                });
            }
            return Ok(bytes);
        }
    }

    async fn visitor_cookie(&self, client: &Client, force_refresh: bool) -> Result<String> {
        if !force_refresh && let Some(value) = self.visitor.read().await.clone() {
            return Ok(value);
        }
        let value = fetch_visitor_cookie(client).await?;
        *self.visitor.write().await = Some(value.clone());
        Ok(value)
    }
}

/// Follow an `mapp.api.weibo.cn/fx/...` short link until it lands on a status
/// or TV page on a reviewed host.
pub async fn expand_short(client: &Client, start: Url) -> Result<WeiboRef> {
    let mut current = start;
    for _ in 0..=MAX_SHORT_REDIRECTS {
        let response = client
            .get(current.clone())
            .header(
                ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .send()
            .await
            .map_err(map_network_error)?;

        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or(Error::UpstreamChanged)?;
            let next = current.join(location).map_err(|_| Error::UpstreamChanged)?;
            match link::normalize(&next) {
                Ok(WeiboRef::Short { url }) => {
                    current = url;
                    continue;
                }
                Ok(target) => return Ok(target),
                Err(Error::UnsupportedUrl(_)) => return Err(Error::UpstreamChanged),
                Err(error) => return Err(error),
            }
        }

        map_status(response.status())?;
        return match link::normalize(&current)? {
            WeiboRef::Short { .. } => Err(Error::UpstreamChanged),
            target => Ok(target),
        };
    }
    Err(Error::UpstreamChanged)
}

async fn fetch_visitor_cookie(client: &Client) -> Result<String> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("cb", "gen_callback")
        .append_pair("fp", FINGERPRINT)
        .finish();
    let response = client
        .post(GENVISITOR_URL)
        .header(ACCEPT, "*/*")
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(REFERER, VISITOR_REFERER)
        .body(body)
        .send()
        .await
        .map_err(|e| Error::Network(format!("获取微博访客标识失败: {}", e.without_url())))?;
    map_visitor_status(response.status())?;
    let bytes = read_limited(response, MAX_VISITOR_BYTES).await?;
    let value = jsonp_value(&bytes)?;
    let tid = value
        .get("data")
        .and_then(|data| data.get("tid"))
        .and_then(Value::as_str)
        .filter(|tid| !tid.is_empty())
        .ok_or(Error::UpstreamChanged)?
        .to_owned();

    let mut url = Url::parse(INCARNATE_URL).map_err(|_| Error::UpstreamChanged)?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("a", "incarnate");
        query.append_pair("t", &tid);
        query.append_pair("w", "2");
        query.append_pair("c", "095");
        query.append_pair("gc", "");
        query.append_pair("cb", "cross_domain");
        query.append_pair("from", "weibo");
        query.append_pair("_rand", "0.123");
    }

    let response = client
        .get(url)
        .header(ACCEPT, "*/*")
        .header(REFERER, VISITOR_REFERER)
        .send()
        .await
        .map_err(|e| Error::Network(format!("获取微博访客 Cookie 失败: {}", e.without_url())))?;
    map_visitor_status(response.status())?;

    let (mut sub, mut subp) = set_cookies(&response);
    let bytes = read_limited(response, MAX_VISITOR_BYTES).await?;
    let value = jsonp_value(&bytes)?;
    let data = value.get("data").ok_or(Error::UpstreamChanged)?;
    if sub.is_none() {
        sub = data.get("sub").and_then(Value::as_str).map(str::to_owned);
    }
    if subp.is_none() {
        subp = data.get("subp").and_then(Value::as_str).map(str::to_owned);
    }
    let sub = sub
        .filter(|value| !value.is_empty())
        .ok_or(Error::UpstreamChanged)?;
    let subp = subp
        .filter(|value| !value.is_empty())
        .ok_or(Error::UpstreamChanged)?;
    Ok(format!("SUB={sub}; SUBP={subp}"))
}

fn set_cookies(response: &Response) -> (Option<String>, Option<String>) {
    let mut sub = None;
    let mut subp = None;
    for header in response.headers().get_all(reqwest::header::SET_COOKIE) {
        let Ok(value) = header.to_str() else {
            continue;
        };
        let Some((name, value)) = value
            .split(';')
            .next()
            .and_then(|pair| pair.split_once('='))
        else {
            continue;
        };
        match name.trim() {
            "SUB" => sub = Some(value.trim().to_owned()),
            "SUBP" => subp = Some(value.trim().to_owned()),
            _ => {}
        }
    }
    (sub, subp)
}

fn jsonp_value(raw: &[u8]) -> Result<Value> {
    let raw = std::str::from_utf8(raw).map_err(|_| Error::UpstreamChanged)?;
    let start = raw.find('(').ok_or(Error::UpstreamChanged)?;
    let end = raw.rfind(')').ok_or(Error::UpstreamChanged)?;
    if end <= start {
        return Err(Error::UpstreamChanged);
    }
    serde_json::from_str(raw[start + 1..end].trim()).map_err(|_| Error::UpstreamChanged)
}

fn payload_needs_auth(bytes: &[u8]) -> bool {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(value) => value.get("ok").and_then(Value::as_i64) == Some(-100),
        Err(_) => bytes
            .iter()
            .find(|byte| !byte.is_ascii_whitespace())
            .is_some_and(|byte| *byte == b'<'),
    }
}

fn payload_is_login_required(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .is_some_and(|value| value.get("ok").and_then(Value::as_i64) == Some(-100))
}

async fn read_limited(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(map_network_error)? {
        if bytes.len() + chunk.len() > limit {
            return Err(Error::UpstreamChanged);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn map_status(status: StatusCode) -> Result<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        status if status.as_u16() == 418 => Err(Error::RateLimited),
        status if status.is_redirection() => Err(Error::UpstreamChanged),
        status => Err(Error::Network(format!("上游返回 HTTP {}", status.as_u16()))),
    }
}

fn map_visitor_status(status: StatusCode) -> Result<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        status if status.as_u16() == 418 => Err(Error::RateLimited),
        status => Err(Error::Network(format!(
            "访客服务返回 HTTP {}",
            status.as_u16()
        ))),
    }
}

fn map_network_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error::Network("请求超时".into())
    } else {
        Error::Network(error.without_url().to_string())
    }
}

/// Normalize Cookie input: supports a Cookie header string or a JSON object.
pub fn normalize_cookie(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let without_prefix = if trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("cookie:"))
    {
        trimmed[7..].trim()
    } else {
        trimmed
    };
    if without_prefix.starts_with('{')
        && without_prefix.ends_with('}')
        && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(without_prefix)
    {
        return map
            .into_iter()
            .map(|(key, value)| {
                let value = match value {
                    Value::String(text) => text,
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                format!("{}={}", key.trim(), value)
            })
            .collect::<Vec<_>>()
            .join("; ");
    }
    without_prefix.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_cookie_inputs() {
        assert_eq!(normalize_cookie(" a=1; b=2 "), "a=1; b=2");
        assert_eq!(normalize_cookie("Cookie: a=1"), "a=1");
        assert_eq!(normalize_cookie(r#"{"a":"1","b":2}"#), "a=1; b=2");
    }

    #[test]
    fn parses_jsonp() {
        let value = jsonp_value(br#"cb({"retcode":20000000,"data":{"tid":"abc"}});"#).unwrap();
        assert_eq!(value["data"]["tid"], "abc");
    }
}
