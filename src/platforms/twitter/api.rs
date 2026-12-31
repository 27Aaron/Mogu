use reqwest::{
    Client, Response, StatusCode,
    header::{ACCEPT, ACCEPT_LANGUAGE, AUTHORIZATION, CONTENT_TYPE, COOKIE},
};
use url::Url;

use crate::{
    cookie::{cookie_value, normalize_cookie},
    error::{Error, Result},
};

use super::constants;

const GRAPHQL_API: &str = "https://api.twitter.com/graphql";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Fetch a tweet via X's public GraphQL endpoint (`TweetResultByRestId`).
///
/// Public tweets work anonymously. A user Cookie (`ct0` + `auth_token`) is
/// optional and only sent when configured.
pub async fn fetch_tweet(
    client: &Client,
    id: &str,
    user_cookie: Option<String>,
) -> Result<Vec<u8>> {
    let query_id = std::env::var("PRISM_TWITTER_QUERY_ID")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| constants::QUERY_ID.to_owned());
    let base = format!("{GRAPHQL_API}/{query_id}/TweetResultByRestId");
    let variables = serde_json::json!({
        "tweetId": id,
        "withCommunity": false,
        "includePromotedContent": false,
        "withVoice": false,
    })
    .to_string();
    let url = Url::parse_with_params(
        &base,
        [
            ("variables", variables.as_str()),
            ("features", constants::FEATURES),
            ("fieldToggles", constants::FIELD_TOGGLES),
        ],
    )
    .map_err(|_| Error::UpstreamChanged)?;

    let mut request = client
        .get(url)
        .header(ACCEPT, "*/*")
        .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
        .header(AUTHORIZATION, bearer_token())
        .header(CONTENT_TYPE, "application/json")
        .header("x-twitter-active-user", "yes")
        .header("x-twitter-client-language", "zh-cn");

    if let Some(cookie) = user_cookie
        .map(|cookie| normalize_cookie(&cookie))
        .filter(|value| !value.is_empty())
    {
        if let Some(csrf) = cookie_value(&cookie, "ct0") {
            request = request.header("x-csrf-token", csrf);
        }
        request = request.header(COOKIE, cookie);
    }

    let response = request.send().await.map_err(map_network_error)?;
    if response.status().is_redirection() {
        return Err(Error::UpstreamChanged);
    }
    map_status(response.status())?;
    read_limited(response, MAX_RESPONSE_BYTES).await
}

fn bearer_token() -> String {
    match std::env::var("PRISM_TWITTER_BEARER") {
        Ok(value) if !value.trim().is_empty() => {
            let value = value.trim();
            if value.starts_with("Bearer ") {
                value.to_owned()
            } else {
                format!("Bearer {value}")
            }
        }
        _ => constants::BEARER.to_owned(),
    }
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
        StatusCode::UNAUTHORIZED => Err(Error::LoginRequired),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        status if status.as_u16() == 418 => Err(Error::RateLimited),
        status if status.is_redirection() => Err(Error::UpstreamChanged),
        status => Err(Error::Network(format!("上游返回 HTTP {}", status.as_u16()))),
    }
}

fn map_network_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error::Network("请求超时".into())
    } else {
        Error::Network(error.without_url().to_string())
    }
}
