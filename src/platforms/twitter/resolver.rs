use std::{fmt, time::Duration};

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT_LANGUAGE, AUTHORIZATION, CONTENT_TYPE, COOKIE, USER_AGENT},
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
    hosts::USER_AGENT_VALUE,
    parse::parse_tweet_graphql,
    share::{TwitterTarget, parse_target},
};

const PUBLIC_WEB_BEARER: &str = "Bearer AAAAAAAAAAAAAAAAAAAAANRILgAAAAAAnNwIzUejRCOuH5E6I8xnZz4puTs%3D1Zv7ttfk8LF81IUq16cHjhLTvJu4FA33AGWWjCpTnA";
const TWEET_GRAPHQL_URL: &str =
    "https://api.twitter.com/graphql/kPLTRmMnzbPTv70___D06w/TweetResultByRestId";
const ARTICLE_REDIRECT_URL: &str =
    "https://api.twitter.com/graphql/zrSRXJmE1vj37AUmkh2oGg/ArticleRedirectScreenQuery";
const TWEET_FEATURES: &str = r#"{"creator_subscriptions_tweet_preview_api_enabled":true,"communities_web_enable_tweet_community_results_fetch":true,"c9s_tweet_anatomy_moderator_badge_enabled":true,"tweetypie_unmention_optimization_enabled":true,"responsive_web_edit_tweet_api_enabled":true,"graphql_is_translatable_rweb_tweet_is_translatable_enabled":true,"view_counts_everywhere_api_enabled":true,"longform_notetweets_consumption_enabled":true,"responsive_web_twitter_article_tweet_consumption_enabled":true,"tweet_awards_web_tipping_enabled":false,"creator_subscriptions_quote_tweet_preview_enabled":false,"freedom_of_speech_not_reach_fetch_enabled":true,"standardized_nudges_misinfo":true,"tweet_with_visibility_results_prefer_gql_limited_actions_policy_enabled":true,"tweet_with_visibility_results_prefer_gql_media_interstitial_enabled":false,"rweb_video_timestamps_enabled":true,"longform_notetweets_rich_text_read_enabled":true,"longform_notetweets_inline_media_enabled":true,"rweb_tipjar_consumption_enabled":true,"responsive_web_graphql_exclude_directive_enabled":true,"verified_phone_label_enabled":false,"responsive_web_graphql_skip_user_profile_image_extensions_enabled":false,"responsive_web_graphql_timeline_navigation_enabled":true,"responsive_web_enhance_cards_enabled":false}"#;
const FIELD_TOGGLES: &str = r#"{"withArticleRichContentState":true,"withArticlePlainText":false}"#;
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub struct TwitterResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    cookie: Option<CookieCredential>,
}

impl fmt::Debug for TwitterResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TwitterResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .finish_non_exhaustive()
    }
}

impl TwitterResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_cookie(cookie: impl Into<String>) -> Result<Self> {
        let cred = CookieCredential::new(cookie)
            .ok_or_else(|| crate::platforms::util::err_cookie_empty("TWITTER_COOKIE"))?;
        Self::with_options(ResolverOptions::default().with_cookie(Some(cred)))
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(DEFAULT_RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Twitter),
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
            PlatformId::Twitter,
            self.cookie.as_ref().map(CookieCredential::as_str),
        )
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(
            url,
            &[
                "x.com",
                "twitter.com",
                "fixupx.com",
                "vxtwitter.com",
                "fxtwitter.com",
            ],
        )?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Twitter),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let target = parse_target(url)?;
        let tweet_id = match target {
            TwitterTarget::Status(id) => id,
            TwitterTarget::Article(article_id) => {
                self.resolve_article_tweet_id(&article_id).await?
            }
        };

        let variables = serde_json::json!({
            "tweetId": tweet_id,
            "withCommunity": false,
            "includePromotedContent": false,
            "withVoice": false,
        })
        .to_string();
        let mut endpoint = Url::parse(TWEET_GRAPHQL_URL).map_err(|_| Error::UpstreamChanged)?;
        endpoint
            .query_pairs_mut()
            .append_pair("variables", &variables)
            .append_pair("features", TWEET_FEATURES)
            .append_pair("fieldToggles", FIELD_TOGGLES);

        let payload = self.fetch_graphql(endpoint).await?;
        parse_tweet_graphql(url, &tweet_id, &payload)
    }

    async fn resolve_article_tweet_id(&self, article_id: &str) -> Result<String> {
        let variables = serde_json::json!({ "articleEntityId": article_id }).to_string();
        let mut endpoint = Url::parse(ARTICLE_REDIRECT_URL).map_err(|_| Error::UpstreamChanged)?;
        endpoint
            .query_pairs_mut()
            .append_pair("variables", &variables);
        let payload = self.fetch_graphql(endpoint).await?;
        payload
            .pointer("/data/article_result_by_rest_id/result/metadata/tweet_results/rest_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .map(str::to_owned)
            .ok_or(Error::UpstreamChanged)
    }

    async fn fetch_graphql(&self, endpoint: Url) -> Result<Value> {
        let mut req = self
            .client
            .get(endpoint)
            .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
            .header(AUTHORIZATION, PUBLIC_WEB_BEARER)
            .header(CONTENT_TYPE, "application/json")
            .header(USER_AGENT, USER_AGENT_VALUE)
            .header("x-twitter-active-user", "yes")
            .header("x-twitter-client-language", "zh-cn");

        if let Some(cookie) = &self.cookie
            && let Some(ct0) = cookie_value(cookie.as_str(), "ct0").filter(|v| !v.is_empty())
            && cookie_value(cookie.as_str(), "auth_token").is_some_and(|v| !v.is_empty())
        {
            req = req
                .header(COOKIE, cookie.as_str())
                .header("x-csrf-token", ct0);
        }

        let response = req.send().await.map_err(|error| {
            map_network_error(
                &error,
                &crate::platforms::util::err_request_timeout(crate::PlatformId::Twitter),
                &crate::platforms::util::err_request_failed(crate::PlatformId::Twitter),
            )
        })?;
        match response.status() {
            StatusCode::TOO_MANY_REQUESTS => return Err(Error::RateLimited),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Error::LoginRequired),
            StatusCode::NOT_FOUND => return Err(Error::NotFound),
            status if !status.is_success() => {
                return Err(crate::platforms::util::err_graphql_http(
                    crate::PlatformId::Twitter,
                    status.as_u16(),
                ));
            }
            _ => {}
        }
        let bytes = read_body_limited(response, MAX_JSON_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_read_timeout(crate::PlatformId::Twitter),
                &crate::platforms::util::err_read_failed(crate::PlatformId::Twitter),
            )
        })
        .await?;
        serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)
    }
}

impl PlatformResolver for TwitterResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        Self::resolve_url(self, url).await
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }
}
