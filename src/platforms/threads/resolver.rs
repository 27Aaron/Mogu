use std::{fmt, time::Duration};

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, CONTENT_TYPE, COOKIE, LOCATION, REFERER, USER_AGENT},
};
use serde_json::{Map, Value};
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
    parse::parse_graphql_post,
    share::{extract_shortcode, is_allowed_threads_host, is_share_link, shortcode_to_pk},
};

const GRAPHQL_URL: &str = "https://www.threads.com/graphql/query";
const THREADS_HOME: &str = "https://www.threads.com/";
const POST_DOC_ID: &str = "27419285281047858";
const X_IG_APP_ID: &str = "238260118697367";
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 6;

const RELAY_PROVIDERS: &[&str] = &[
    "BarcelonaHasPermalinkIndentation",
    "BarcelonaIsLoggedIn",
    "BarcelonaHasPostAuthorNotifControls",
    "BarcelonaShouldShowFediverseM1Features",
    "BarcelonaHasPermalinkPodcastCard",
    "BarcelonaHasDearAlgoConsumption",
    "BarcelonaHasEventBadge",
    "BarcelonaGenAIRepliesEnabled",
    "BarcelonaIsSearchDiscoveryEnabled",
    "BarcelonaHasCommunities",
    "BarcelonaHasGameScoreShare",
    "BarcelonaHasPublicViewCountCard",
    "BarcelonaHasCommunityEntityCard",
    "BarcelonaHasScorecardCommunity",
    "BarcelonaHasSportTeamAllegianceCard",
    "BarcelonaHasMusic",
    "BarcelonaHasNewspaperLinkStyle",
    "BarcelonaHasMessaging",
    "BarcelonaHasPodcastTextFragments",
    "BarcelonaShouldFulfillLightboxQuery",
    "BarcelonaHasViewerReplied",
    "BarcelonaHasPrivateRepliesDeprecation",
    "BarcelonaHasGhostPostEmojiActivation",
    "BarcelonaOptionalCookiesEnabled",
    "BarcelonaHasDearAlgoWebProduction",
    "BarcelonaHasWebFavicons",
    "BarcelonaIsCrawler",
    "BarcelonaHasCommunityTopContributors",
    "BarcelonaCanSeeSponsoredContent",
    "BarcelonaShouldShowFediverseM075Features",
    "BarcelonaIsInternalUser",
];

#[derive(Clone)]
pub struct ThreadsResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    cookie: Option<CookieCredential>,
}

impl fmt::Debug for ThreadsResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ThreadsResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .finish_non_exhaustive()
    }
}

impl ThreadsResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_cookie(cookie: impl Into<String>) -> Result<Self> {
        let cred = CookieCredential::new(cookie)
            .ok_or_else(|| crate::platforms::util::err_cookie_empty("THREADS_COOKIE"))?;
        Self::with_options(ResolverOptions::default().with_cookie(Some(cred)))
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(DEFAULT_RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Threads),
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
            PlatformId::Threads,
            self.cookie.as_ref().map(CookieCredential::as_str),
        )
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(url, &["threads.com", "threads.net"])?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Threads),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let canonical = if is_share_link(url) {
            self.expand_share_link(url).await?
        } else {
            url.clone()
        };
        let shortcode = extract_shortcode(&canonical).ok_or(Error::UnsupportedUrl)?;
        let pk = shortcode_to_pk(&shortcode)?;

        let mut cookie_header = self
            .cookie
            .as_ref()
            .map(|c| c.as_str().to_owned())
            .unwrap_or_default();
        let mut csrf = cookie_value(&cookie_header, "csrftoken").filter(|v| !v.is_empty());

        if csrf.is_none()
            && let Some(fetched) = self.fetch_anon_csrftoken().await
        {
            if !cookie_header.is_empty() {
                cookie_header.push_str("; ");
            }
            cookie_header.push_str("csrftoken=");
            cookie_header.push_str(&fetched);
            csrf = Some(fetched);
        }

        let mut vars = Map::new();
        vars.insert("postID".into(), Value::String(pk.to_string()));
        for name in RELAY_PROVIDERS {
            vars.insert(
                format!("__relay_internal__pv__{name}relayprovider"),
                Value::Bool(false),
            );
        }
        let vars_json =
            serde_json::to_string(&Value::Object(vars)).map_err(|_| Error::UpstreamChanged)?;

        let form_body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("variables", &vars_json)
            .append_pair("doc_id", POST_DOC_ID)
            .append_pair("server_timestamps", "true")
            .finish();
        let mut request = self
            .client
            .post(GRAPHQL_URL)
            .header(ACCEPT, "*/*")
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(REFERER, THREADS_HOME)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .header("X-IG-App-ID", X_IG_APP_ID)
            .body(form_body);
        if !cookie_header.is_empty() {
            request = request.header(COOKIE, cookie_header);
        }
        if let Some(token) = csrf {
            request = request.header("x-csrftoken", token);
        }

        let response = request.send().await.map_err(|error| {
            map_network_error(
                &error,
                &crate::platforms::util::err_request_timeout(crate::PlatformId::Threads),
                &crate::platforms::util::err_request_failed(crate::PlatformId::Threads),
            )
        })?;
        match response.status() {
            StatusCode::TOO_MANY_REQUESTS => return Err(Error::RateLimited),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Error::LoginRequired),
            status if !status.is_success() => {
                return Err(crate::platforms::util::err_graphql_http(
                    crate::PlatformId::Threads,
                    status.as_u16(),
                ));
            }
            _ => {}
        }

        let bytes = read_body_limited(response, MAX_BODY_BYTES, |error| {
            map_network_error(
                error,
                &crate::platforms::util::err_read_timeout(crate::PlatformId::Threads),
                &crate::platforms::util::err_read_failed(crate::PlatformId::Threads),
            )
        })
        .await?;
        let payload: Value = serde_json::from_slice(&bytes).map_err(|_| Error::LoginRequired)?;
        parse_graphql_post(&canonical, &shortcode, &payload)
    }

    async fn fetch_anon_csrftoken(&self) -> Option<String> {
        let response = self
            .client
            .get(THREADS_HOME)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .send()
            .await
            .ok()?;
        for header in response.headers().get_all(reqwest::header::SET_COOKIE) {
            if let Ok(raw) = header.to_str()
                && let Some(first) = raw.split(';').next()
                && let Some((name, value)) = first.split_once('=')
                && name.trim() == "csrftoken"
                && !value.trim().is_empty()
            {
                return Some(value.trim().to_owned());
            }
        }
        None
    }

    async fn expand_share_link(&self, url: &Url) -> Result<Url> {
        let mut current = url.clone();
        for _ in 0..MAX_REDIRECTS {
            if !is_allowed_threads_host(&current) {
                return Err(crate::platforms::util::err_redirect_disallowed(
                    crate::PlatformId::Threads,
                ));
            }
            let response = self
                .client
                .get(current.clone())
                .send()
                .await
                .map_err(|error| {
                    map_network_error(
                        &error,
                        &crate::platforms::util::err_short_url_request_timeout(
                            crate::PlatformId::Threads,
                        ),
                        &crate::platforms::util::err_short_url_request_failed(
                            crate::PlatformId::Threads,
                        ),
                    )
                })?;
            if !response.status().is_redirection() {
                if extract_shortcode(response.url()).is_some() {
                    return Ok(response.url().clone());
                }
                return Err(Error::UpstreamChanged);
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(Error::UpstreamChanged)?;
            current = current.join(location).map_err(|_| Error::UpstreamChanged)?;
            if current.scheme() == "http" {
                let _ = current.set_scheme("https");
            }
            if !is_allowed_threads_host(&current) {
                return Err(crate::platforms::util::err_redirect_disallowed(
                    crate::PlatformId::Threads,
                ));
            }
            if extract_shortcode(&current).is_some() {
                return Ok(current);
            }
        }
        Err(crate::platforms::util::err_redirect_too_many(
            crate::PlatformId::Threads,
        ))
    }
}

impl PlatformResolver for ThreadsResolver {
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
