use std::{fmt, time::Duration};

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, ACCEPT_LANGUAGE, COOKIE, ORIGIN, REFERER, USER_AGENT},
};
use serde_json::Value;
use url::Url;

use crate::{
    Error, PlatformId, ResolvedPost, Result,
    auth::{CookieCredential, CredentialStatus, assess_cookie_for_platform, cookie_value},
    platforms::{
        PlatformResolver, PlatformSpec,
        util::{
            DEFAULT_RESOLVE_TIMEOUT, ResolverOptions, map_network_error, read_body_limited,
            resolve_with_timeout, resolver_http_client_with_proxy,
        },
    },
};

use super::{
    SPEC, extract_share_url,
    parse::{
        extract_daily_origin_url, parse_pin, parse_qa_answer, parse_question_only, parse_zhuanlan,
    },
    share::{ZhihuTarget, canonical_url, parse_target},
    sign::{ZSE_93, sign_x_zse_96},
};

const EDGE_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/123.0.0.0 Safari/537.36 Edg/123.0.0.0";
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub struct ZhihuResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    cookie: Option<CookieCredential>,
}

impl fmt::Debug for ZhihuResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ZhihuResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .finish_non_exhaustive()
    }
}

impl ZhihuResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_cookie(cookie: impl Into<String>) -> Result<Self> {
        let cred = CookieCredential::new(cookie)
            .ok_or_else(|| crate::platforms::util::err_cookie_empty("ZHIHU_COOKIE"))?;
        Self::with_options(ResolverOptions::default().with_cookie(Some(cred)))
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(DEFAULT_RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Zhihu),
        )?;
        Ok(Self {
            client,
            timeout,
            proxy: options.proxy,
            cookie: options.cookie,
        })
    }

    pub fn credential_status(&self) -> CredentialStatus {
        assess_cookie_for_platform(
            PlatformId::Zhihu,
            self.cookie.as_ref().map(CookieCredential::as_str),
        )
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(url, &["zhihu.com"])?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Zhihu),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let target = parse_target(url)?;
        // Validate credentials before making any upstream calls (including Daily).
        let cookie = self.cookie.as_ref().ok_or(Error::LoginRequired)?;
        let d_c0 = cookie_value(cookie.as_str(), "d_c0")
            .filter(|v| !v.is_empty())
            .ok_or(Error::LoginRequired)?;

        let resolved_target = match target {
            ZhihuTarget::Daily(story_id) => {
                let story_url =
                    Url::parse(&format!("https://daily.zhihu.com/api/7/story/{story_id}"))
                        .map_err(|_| Error::UpstreamChanged)?;
                let story = self.fetch_unsigned_json(story_url).await?;
                let body = story
                    .get("body")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let origin = extract_daily_origin_url(body).ok_or(Error::NotFound)?;
                crate::platforms::util::ensure_direct_url_host(&origin, &["zhihu.com"])?;
                let extracted = extract_share_url(origin.as_str())?;
                parse_target(&extracted)?
            }
            other => other,
        };

        let canonical = canonical_url(&resolved_target)?;
        match resolved_target {
            ZhihuTarget::Question {
                question_id: _,
                answer_id: Some(aid),
            } => {
                let data = self.fetch_answer(&aid, cookie.as_str(), &d_c0).await?;
                parse_qa_answer(&canonical, &aid, &data)
            }
            ZhihuTarget::Answer(aid) => {
                let data = self.fetch_answer(&aid, cookie.as_str(), &d_c0).await?;
                parse_qa_answer(&canonical, &aid, &data)
            }
            ZhihuTarget::Question {
                question_id,
                answer_id: None,
            } => {
                let answers_url = Url::parse(&format!(
                    "https://www.zhihu.com/api/v4/questions/{question_id}/answers"
                ))
                .map_err(|_| Error::UpstreamChanged)?;
                let answers = self
                    .fetch_signed_json(
                        &answers_url,
                        &[
                            ("offset", ""),
                            ("limit", "1"),
                            ("sort_by", "default"),
                            ("include", "data[*].content"),
                        ],
                        cookie.as_str(),
                        &d_c0,
                    )
                    .await?;
                if let Some(first_answer) = answers.pointer("/data/0")
                    && let Some(first_id) = first_answer
                        .get("id")
                        .and_then(|v| {
                            v.as_str()
                                .map(str::to_owned)
                                .or_else(|| v.as_u64().map(|n| n.to_string()))
                        })
                        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
                {
                    if let Ok(post) = parse_qa_answer(&canonical, &first_id, first_answer) {
                        return Ok(post);
                    }
                    let data = self.fetch_answer(&first_id, cookie.as_str(), &d_c0).await?;
                    return parse_qa_answer(&canonical, &first_id, &data);
                }
                let q_url = Url::parse(&format!(
                    "https://www.zhihu.com/api/v4/questions/{question_id}"
                ))
                .map_err(|_| Error::UpstreamChanged)?;
                let q_data = self
                    .fetch_signed_json(&q_url, &[], cookie.as_str(), &d_c0)
                    .await?;
                parse_question_only(&canonical, &question_id, &q_data)
            }
            ZhihuTarget::Zhuanlan(id) => {
                let api_url = Url::parse(&format!("https://zhuanlan.zhihu.com/api/articles/{id}"))
                    .map_err(|_| Error::UpstreamChanged)?;
                let data = self
                    .fetch_signed_json(&api_url, &[], cookie.as_str(), &d_c0)
                    .await?;
                parse_zhuanlan(&canonical, &id, &data)
            }
            ZhihuTarget::Pin(id) => {
                let api_url = Url::parse(&format!("https://www.zhihu.com/api/v4/pins/{id}"))
                    .map_err(|_| Error::UpstreamChanged)?;
                let data = self
                    .fetch_signed_json(&api_url, &[], cookie.as_str(), &d_c0)
                    .await?;
                parse_pin(&canonical, &id, &data)
            }
            ZhihuTarget::Daily(_) => Err(Error::UpstreamChanged),
        }
    }

    async fn fetch_answer(&self, aid: &str, cookie: &str, d_c0: &str) -> Result<Value> {
        let api_url = Url::parse(&format!("https://www.zhihu.com/api/v4/answers/{aid}"))
            .map_err(|_| Error::UpstreamChanged)?;
        self.fetch_signed_json(&api_url, &[("include", "data[*].content")], cookie, d_c0)
            .await
    }

    async fn fetch_signed_json(
        &self,
        base_url: &Url,
        params: &[(&str, &str)],
        cookie: &str,
        d_c0: &str,
    ) -> Result<Value> {
        let sig = sign_x_zse_96(base_url, params, d_c0);
        let mut url = base_url.clone();
        if !params.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in params {
                pairs.append_pair(k, v);
            }
        }
        let response = self
            .client
            .get(url)
            .header(ACCEPT, "*/*")
            .header(
                ACCEPT_LANGUAGE,
                "zh-CN,zh;q=0.9,en;q=0.8,en-GB;q=0.7,en-US;q=0.6",
            )
            .header(ORIGIN, "https://zhuanlan.zhihu.com")
            .header(REFERER, "https://zhuanlan.zhihu.com/")
            .header(USER_AGENT, EDGE_UA)
            .header("x-requested-with", "fetch")
            .header("x-zse-93", ZSE_93)
            .header("x-zse-96", sig)
            .header(COOKIE, cookie)
            .send()
            .await
            .map_err(|error| {
                map_network_error(
                    &error,
                    &crate::platforms::util::err_request_timeout(crate::PlatformId::Zhihu),
                    &crate::platforms::util::err_request_failed(crate::PlatformId::Zhihu),
                )
            })?;
        Self::decode_api_response(response).await
    }

    async fn fetch_unsigned_json(&self, url: Url) -> Result<Value> {
        let response = self
            .client
            .get(url)
            .header(USER_AGENT, EDGE_UA)
            .send()
            .await
            .map_err(|error| {
                map_network_error(
                    &error,
                    crate::i18n::t("platform.zhihu.daily_request_timeout"),
                    crate::i18n::t("platform.zhihu.daily_request_failed"),
                )
            })?;
        Self::decode_api_response(response).await
    }

    async fn decode_api_response(response: reqwest::Response) -> Result<Value> {
        let status = response.status();
        let bytes = read_body_limited(response, MAX_JSON_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_read_timeout(crate::PlatformId::Zhihu),
                &crate::platforms::util::err_read_failed(crate::PlatformId::Zhihu),
            )
        })
        .await?;
        if let Ok(payload) = serde_json::from_slice::<Value>(&bytes) {
            if let Some(err) = payload.get("error") {
                let code = err.get("code").and_then(Value::as_i64).unwrap_or(0);
                return Err(match code {
                    4041 | 404 => Error::NotFound,
                    100 | 100003 | 401 => Error::LoginRequired,
                    40362 => Error::RateLimited,
                    _ if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN => {
                        Error::LoginRequired
                    }
                    _ => Error::UpstreamChanged,
                });
            }
            if status.is_success() {
                return Ok(payload);
            }
        }
        match status {
            StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::LoginRequired),
            StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
            _ => Err(crate::platforms::util::err_api_http(
                crate::PlatformId::Zhihu,
                status.as_u16(),
            )),
        }
    }
}

impl PlatformResolver for ZhihuResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        Self::resolve_url(self, url).await
    }
}
