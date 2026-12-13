//! Yuanbao and Weixin API payload, cookie, and response helpers.

use reqwest::{Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Error, Result,
    auth::cookie_value as shared_cookie_value,
    platforms::util::{map_network_error as map_network_error_msg, read_body_limited},
};

const MAX_JSON_BYTES: usize = 2 * 1024 * 1024;

/// Upstream error codes that mean the Yuanbao cookie is missing or expired.
const LOGIN_ERROR_CODES: &[i64] = &[20000];

/// Returns a non-empty cookie value.
pub(super) fn cookie_value(cookie: &str, name: &str) -> Option<String> {
    shared_cookie_value(cookie, name).filter(|value| !value.is_empty())
}

pub(super) fn text_at(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(value_to_string).and_then(non_empty)
}

pub(super) fn number_at(value: &Value, key: &str) -> Option<u64> {
    let value = value.get(key)?;
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse::<u64>().ok())
}

pub(super) fn integer_at(value: &Value, key: &str) -> Option<i64> {
    let value = value.get(key)?;
    value
        .as_i64()
        .or_else(|| value.as_str()?.parse::<i64>().ok())
}

pub(super) fn value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

pub(super) fn value_to_text(value: Option<&Value>) -> String {
    value
        .and_then(value_to_string)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(super) fn non_empty(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else if trimmed.len() == value.len() {
        Some(value)
    } else {
        Some(trimmed.to_owned())
    }
}

pub(super) fn response_looks_like_login(value: &Value) -> bool {
    let mut sources = vec![value];
    if let Some(error) = error_object(value) {
        sources.push(error);
    }
    sources.into_iter().any(|source| {
        ["msg", "errMsg", "message"]
            .into_iter()
            .map(|key| value_to_text(source.get(key)))
            .any(|message| {
                // "登录" and "未登录" are verbatim upstream messages; do not
                // translate them or the check stops matching live payloads.
                ["login", "登录", "cookie", "unauthorized", "未登录"]
                    .iter()
                    .any(|word| message.contains(word))
            })
    })
}

pub(super) fn feed_error_looks_like_not_found(value: &Value) -> bool {
    let mut text = value_to_text(value.get("errMsg"));
    if let Some(data) = value.get("data") {
        text.push(' ');
        text.push_str(&value_to_text(data.get("errMsg")));
        if let Some(feed_error) = data.get("errMsg") {
            for key in ["title", "content"] {
                if let Some(part) = text_at(feed_error, key) {
                    text.push(' ');
                    text.push_str(&part.to_ascii_lowercase());
                }
            }
        }
    }
    // "不存在" and "删除" are verbatim upstream messages; do not translate
    // them or the check stops matching live payloads.
    ["不存在", "删除", "not exist", "not found"]
        .iter()
        .any(|word| text.contains(word))
}

/// Classifies a Yuanbao parse response before decoding its `data` payload.
pub(super) fn parse_data_from_response(value: &Value) -> Result<ParseData> {
    if let Some(code) = response_error_code(value) {
        return Err(
            if LOGIN_ERROR_CODES.contains(&code) || response_looks_like_login(value) {
                Error::LoginRequired
            } else {
                upstream_error(value)
            },
        );
    }

    let data = value
        .get("data")
        .filter(|data| !data.is_null())
        .ok_or_else(|| {
            if response_looks_like_login(value) {
                Error::LoginRequired
            } else {
                Error::NotFound
            }
        })?;
    let parsed = ParseData::deserialize(data).map_err(|_| Error::UpstreamChanged)?;
    if parsed.playable_url.trim().is_empty() {
        return Err(Error::NotFound);
    }
    Ok(parsed)
}

fn error_object(value: &Value) -> Option<&Value> {
    value.get("error").filter(|error| !error.is_null())
}

fn response_error_code(value: &Value) -> Option<i64> {
    integer_at(value, "code")
        .filter(|code| *code != 0)
        .or_else(|| {
            error_object(value)
                .and_then(|error| integer_at(error, "code"))
                .filter(|code| *code != 0)
        })
}

fn upstream_error(value: &Value) -> Error {
    upstream_error_message(value)
        .map(Error::PlatformUnavailable)
        .unwrap_or(Error::UpstreamChanged)
}

fn upstream_error_message(value: &Value) -> Option<String> {
    let mut sources = Vec::new();
    if let Some(error) = error_object(value) {
        sources.push(error);
    }
    sources.push(value);
    sources
        .into_iter()
        .find_map(|source| {
            ["message", "msg", "errMsg"]
                .into_iter()
                .find_map(|key| text_at(source, key))
        })
        .map(|message| {
            message
                .chars()
                .filter(|character| !character.is_control())
                .take(256)
                .collect::<String>()
        })
        .filter(|message| !message.is_empty())
}

pub(super) fn map_status(status: StatusCode, yuanbao: bool) -> Result<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN if yuanbao => Err(Error::LoginRequired),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::NotFound),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
        StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        _ => Err(Error::Network(format!("上游回傳 HTTP {}", status.as_u16()))),
    }
}

pub(super) fn map_network_error(error: &reqwest::Error) -> Error {
    map_network_error_msg(error, "上游請求逾時", "無法連接上游服務")
}

pub(super) async fn read_json(response: Response) -> Result<Value> {
    let bytes = read_body_limited(response, MAX_JSON_BYTES, map_network_error).await?;
    serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)
}

#[derive(Serialize)]
pub(super) struct ParseRequest<'a> {
    #[serde(rename = "type")]
    pub(super) kind: &'a str,
    pub(super) url: &'a str,
    pub(super) scene: u8,
}

#[derive(Debug, Deserialize)]
pub(super) struct ParseData {
    #[serde(default)]
    pub(super) wx_export_id: String,
    #[serde(default)]
    pub(super) cover_url: String,
    #[serde(default)]
    pub(super) desc: String,
    #[serde(default)]
    pub(super) playable_url: String,
}

#[derive(Serialize)]
pub(super) struct FeedRequest<'a> {
    #[serde(rename = "baseReq")]
    pub(super) base_req: FeedBaseRequest<'a>,
    #[serde(rename = "exportId")]
    pub(super) export_id: &'a str,
}

#[derive(Serialize)]
pub(super) struct FeedBaseRequest<'a> {
    #[serde(rename = "generalToken")]
    pub(super) general_token: &'a str,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn nested_login_error_code_requires_login() {
        let value = json!({"error": {"code": "20000", "message": "登入已過期"}});
        assert!(matches!(
            parse_data_from_response(&value),
            Err(Error::LoginRequired)
        ));
    }

    #[test]
    fn top_level_login_error_code_requires_login() {
        let value = json!({"code": 20000, "message": "登录已过期"});
        assert!(matches!(
            parse_data_from_response(&value),
            Err(Error::LoginRequired)
        ));
    }

    #[test]
    fn login_words_are_detected_in_nested_error() {
        let value = json!({"error": {"code": 1, "message": "请先登录"}});
        assert!(response_looks_like_login(&value));
        assert!(matches!(
            parse_data_from_response(&value),
            Err(Error::LoginRequired)
        ));
    }

    #[test]
    fn other_upstream_errors_keep_their_message() {
        let value = json!({"error": {"code": 500, "message": "系統繁忙"}});
        assert!(matches!(
            parse_data_from_response(&value),
            Err(Error::PlatformUnavailable(message)) if message == "系統繁忙"
        ));
    }

    #[test]
    fn missing_data_and_empty_playable_url_are_not_found() {
        assert!(matches!(
            parse_data_from_response(&json!({"code": 0})),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            parse_data_from_response(&json!({
                "code": 0,
                "data": {"playable_url": "  "}
            })),
            Err(Error::NotFound)
        ));
    }

    #[test]
    fn successful_parse_data_is_decoded() {
        let value = json!({
            "code": 0,
            "data": {
                "playable_url": "https://example.invalid/?token=t",
                "wx_export_id": "export-id"
            }
        });
        let data = parse_data_from_response(&value).expect("parse data");
        assert_eq!(data.wx_export_id, "export-id");
    }

    #[test]
    fn feed_error_matches_not_found_in_nested_message() {
        let value = json!({
            "errCode": 1,
            "data": {"errMsg": {"title": "视频不存在", "content": "已删除"}}
        });
        assert!(feed_error_looks_like_not_found(&value));

        let value = json!({
            "errCode": 1,
            "data": {"errMsg": {"title": "系统繁忙"}}
        });
        assert!(!feed_error_looks_like_not_found(&value));
    }
}
