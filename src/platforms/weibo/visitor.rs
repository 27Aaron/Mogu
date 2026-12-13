//! Anonymous visitor cookie for public Weibo API requests.

use std::time::Duration;

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, CONTENT_TYPE, REFERER, USER_AGENT},
};
use serde_json::Value;
use url::Url;

use crate::{
    Error, Result,
    platforms::util::{map_network_error, read_body_limited},
};

use super::hosts::USER_AGENT_VALUE;

const GENVISITOR_URL: &str = "https://passport.weibo.com/visitor/genvisitor";
const INCARNATE_URL: &str = "https://passport.weibo.com/visitor/visitor";
const VISITOR_REFERER: &str = "https://passport.weibo.com/visitor/visitor";
const FINGERPRINT: &str = r#"{"os":"1","browser":"Chrome140,0,0,0","fonts":"undefined","screenInfo":"1920*1080*24","plugins":""}"#;
const MAX_VISITOR_BYTES: usize = 64 * 1024;
const VISITOR_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) async fn fetch_cookie(client: &Client) -> Result<String> {
    tokio::time::timeout(VISITOR_TIMEOUT, fetch_cookie_inner(client))
        .await
        .map_err(|_| Error::Network("微博訪客驗證逾時".into()))?
}

async fn fetch_cookie_inner(client: &Client) -> Result<String> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("cb", "gen_callback")
        .append_pair("fp", FINGERPRINT)
        .finish();
    let response = client
        .post(GENVISITOR_URL)
        .header(ACCEPT, "*/*")
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(REFERER, VISITOR_REFERER)
        .header(USER_AGENT, USER_AGENT_VALUE)
        .body(body)
        .send()
        .await
        .map_err(|error| map_network_error(&error, "微博訪客驗證逾時", "無法連線微博"))?;
    map_status(response.status())?;
    let bytes = read_body_limited(response, MAX_VISITOR_BYTES, |error| {
        map_network_error(error, "微博訪客驗證逾時", "無法連線微博")
    })
    .await?;
    let value = jsonp_value(&bytes)?;
    let tid = value
        .get("data")
        .and_then(|data| data.get("tid"))
        .and_then(Value::as_str)
        .filter(|tid| !tid.is_empty())
        .ok_or(Error::UpstreamChanged)?;

    let mut url = Url::parse(INCARNATE_URL).expect("constant visitor URL must parse");
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("a", "incarnate");
        query.append_pair("t", tid);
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
        .header(USER_AGENT, USER_AGENT_VALUE)
        .send()
        .await
        .map_err(|error| map_network_error(&error, "微博訪客驗證逾時", "無法連線微博"))?;
    map_status(response.status())?;
    let (set_sub, set_subp) = set_cookies(&response);
    let bytes = read_body_limited(response, MAX_VISITOR_BYTES, |error| {
        map_network_error(error, "微博訪客驗證逾時", "無法連線微博")
    })
    .await?;
    let value = jsonp_value(&bytes)?;
    let data = value.get("data").ok_or(Error::UpstreamChanged)?;
    let sub = set_sub
        .or_else(|| data.get("sub").and_then(Value::as_str).map(str::to_owned))
        .filter(|value| !value.is_empty())
        .ok_or(Error::UpstreamChanged)?;
    let subp = set_subp
        .or_else(|| data.get("subp").and_then(Value::as_str).map(str::to_owned))
        .filter(|value| !value.is_empty())
        .ok_or(Error::UpstreamChanged)?;
    Ok(format!("SUB={sub}; SUBP={subp}"))
}

fn set_cookies(response: &reqwest::Response) -> (Option<String>, Option<String>) {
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

fn map_status(status: StatusCode) -> Result<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        status if status.as_u16() == 418 => Err(Error::RateLimited),
        status if status.is_redirection() => Err(Error::UpstreamChanged),
        status => Err(Error::Network(format!("上游回傳 HTTP {}", status.as_u16()))),
    }
}
