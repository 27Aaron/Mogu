use std::{fmt, time::Duration};

use regex::Regex;
use serde_json::{Value, json};
use url::Url;
use wreq::{Client, StatusCode, header};

use crate::{
    Error, FallbackStage, PlatformId, ResolvedPost, Result,
    auth::{CookieCredential, CredentialStatus, assess_cookie_for_platform, cookie_value},
    fallback::run_fallback,
    media::{YtDlpConfig, ytdlp},
    platforms::{
        PlatformResolver, PlatformSpec,
        tls_client::{browser_tls_client, read_wreq_body_limited},
        util::{DEFAULT_RESOLVE_TIMEOUT, ResolverOptions, resolve_with_timeout},
    },
};

use super::{
    SPEC, extract_share_url,
    parse::{
        build_post_from_ytdlp, extract_embed_shortcode_media, parse_graph_node, parse_v1_post,
    },
    share::{extract_shortcode, is_allowed_instagram_host, is_share_link, shortcode_to_media_id},
};

const HOME_URL: &str = "https://www.instagram.com/";
const GRAPHQL_URL: &str = "https://www.instagram.com/api/graphql";
const APP_ID: &str = "936619743392459";
const ASBD_ID: &str = "359341";
const DOC_ID: &str = "27130156389949648";
const MOBILE_UA: &str =
    "Mozilla/5.0 (iPhone; CPU iPhone OS 16_0 like Mac OS X) AppleWebKit/605.1.15";
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 6;

#[derive(Clone)]
pub struct InstagramResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    cookie: Option<CookieCredential>,
}

impl fmt::Debug for InstagramResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InstagramResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("has_cookie", &self.cookie.is_some())
            .finish_non_exhaustive()
    }
}

impl InstagramResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_cookie(cookie: impl Into<String>) -> Result<Self> {
        let cred = CookieCredential::new(cookie)
            .ok_or_else(|| crate::platforms::util::err_cookie_empty("INSTAGRAM_COOKIE"))?;
        Self::with_options(ResolverOptions::default().with_cookie(Some(cred)))
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(DEFAULT_RESOLVE_TIMEOUT);
        // Keep the shared client stateless so authenticated Set-Cookie headers
        // cannot leak into subsequent anonymous stages.
        let client = browser_tls_client(
            timeout,
            options.proxy.as_ref(),
            false,
            &crate::platforms::util::err_tls_init(PlatformId::Instagram),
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
            PlatformId::Instagram,
            self.cookie.as_ref().map(CookieCredential::as_str),
        )
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(url, &["instagram.com"])?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(&url),
            &crate::platforms::util::err_resolve_timeout(PlatformId::Instagram),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let target = if is_share_link(url) {
            self.expand_share_link(url).await?
        } else {
            url.clone()
        };
        let shortcode = extract_shortcode(&target).ok_or(Error::UnsupportedUrl)?;
        let media_id = shortcode_to_media_id(&shortcode)?.to_string();

        let mut stages: Vec<FallbackStage<'_, ResolvedPost>> = Vec::new();
        if self.cookie.is_some() {
            let sc = shortcode.clone();
            let mid = media_id.clone();
            stages.push(FallbackStage::new("v1-api", true, move || async move {
                self.fetch_v1_authenticated(&sc, &mid).await
            }));
        }
        {
            let sc = shortcode.clone();
            let mid = media_id.clone();
            stages.push(FallbackStage::new("graphql", false, move || async move {
                self.fetch_logged_out_graphql(&sc, &mid).await
            }));
        }
        {
            let sc = shortcode.clone();
            stages.push(FallbackStage::new("embed", false, move || async move {
                self.fetch_embed(&sc).await
            }));
        }
        {
            let sc = shortcode.clone();
            stages.push(FallbackStage::new(
                "yt-dlp",
                self.cookie.is_some(),
                move || async move { self.fetch_via_ytdlp(&sc).await },
            ));
        }

        // Do not let an expired cookie's `LoginRequired` halt anonymous fallbacks
        // that can still resolve public posts.
        run_fallback(stages, |error| {
            matches!(
                error,
                Error::NotFound
                    | Error::UnsupportedUrl
                    | Error::UnsupportedContent(_)
                    | Error::RateLimited
            )
        })
        .await
    }

    async fn fetch_v1_authenticated(
        &self,
        shortcode: &str,
        media_id: &str,
    ) -> Result<ResolvedPost> {
        let cookie = self.cookie.as_ref().ok_or(Error::LoginRequired)?;
        let csrf = cookie_value(cookie.as_str(), "csrftoken").unwrap_or_default();
        let endpoint = format!("https://www.instagram.com/api/v1/media/{media_id}/info/");
        let response = self
            .client
            .get(&endpoint)
            .header("X-IG-App-ID", APP_ID)
            .header("X-ASBD-ID", ASBD_ID)
            .header("X-IG-WWW-Claim", "0")
            .header("X-CSRFToken", csrf)
            .header(header::ORIGIN, "https://www.instagram.com")
            .header(
                header::REFERER,
                format!("https://www.instagram.com/p/{shortcode}/"),
            )
            .header(header::COOKIE, cookie.as_str())
            .send()
            .await
            .map_err(|_| {
                Error::Network(crate::i18n::t("platform.instagram.v1_request_failed").into())
            })?;
        if response.status().is_redirection() {
            return Err(Error::LoginRequired);
        }
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            return Err(Error::RateLimited);
        }
        if !response.status().is_success() {
            let code = response.status().as_u16().to_string();
            return Err(Error::Network(crate::i18n::tf(
                "platform.instagram.v1_http",
                &[("status", &code)],
            )));
        }
        let bytes = read_wreq_body_limited(
            response,
            MAX_BODY_BYTES,
            &crate::platforms::util::err_read_timeout(PlatformId::Instagram),
            &crate::platforms::util::err_read_failed(PlatformId::Instagram),
        )
        .await?;
        let payload: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
        let item = payload
            .pointer("/items/0")
            .filter(|v| v.is_object())
            .ok_or(Error::MediaUnavailable)?;
        parse_v1_post(shortcode, item)
    }

    async fn fetch_logged_out_graphql(
        &self,
        shortcode: &str,
        media_id: &str,
    ) -> Result<ResolvedPost> {
        let home = self.client.get(HOME_URL).send().await.map_err(|_| {
            Error::Network(crate::i18n::t("platform.instagram.home_request_failed").into())
        })?;
        if !home.status().is_success() {
            let code = home.status().as_u16().to_string();
            return Err(Error::Network(crate::i18n::tf(
                "platform.instagram.home_http",
                &[("status", &code)],
            )));
        }
        let mut csrf = String::new();
        let mut session_cookies = Vec::new();
        for header in home.headers().get_all(header::SET_COOKIE) {
            if let Ok(raw) = header.to_str()
                && let Some(first) = raw.split(';').next()
                && let Some((k, v)) = first.split_once('=')
            {
                let key = k.trim();
                let val = v.trim();
                if !key.is_empty() && !val.is_empty() {
                    if key == "csrftoken" {
                        csrf = val.to_owned();
                    }
                    session_cookies.push(format!("{key}={val}"));
                }
            }
        }
        let home_bytes = read_wreq_body_limited(
            home,
            MAX_BODY_BYTES,
            crate::i18n::t("platform.instagram.home_read_timeout"),
            crate::i18n::t("platform.instagram.home_read_failed"),
        )
        .await?;
        let home_html = String::from_utf8_lossy(&home_bytes);
        static LSD_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
        let lsd = LSD_RE
            .get_or_init(|| {
                Regex::new(r#"\["LSD",\[\],\{"token":"([^"]+)""#).expect("constant LSD regex")
            })
            .captures(&home_html)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_owned())
            .ok_or(Error::UpstreamChanged)?;

        let vars = json!({ "media_id": media_id }).to_string();
        let form = [
            ("lsd", lsd.as_str()),
            ("fb_api_caller_class", "RelayModern"),
            (
                "fb_api_req_friendly_name",
                "PolarisLoggedOutDesktopWWWPostRootContentQuery",
            ),
            ("server_timestamps", "true"),
            ("variables", vars.as_str()),
            ("doc_id", DOC_ID),
        ];

        let mut post_req = self
            .client
            .post(GRAPHQL_URL)
            .header("X-IG-App-ID", APP_ID)
            .header("X-ASBD-ID", ASBD_ID)
            .header("X-IG-WWW-Claim", "0")
            .header(header::ORIGIN, "https://www.instagram.com")
            .header(header::ACCEPT, "*/*")
            .header(
                "X-FB-Friendly-Name",
                "PolarisLoggedOutDesktopWWWPostRootContentQuery",
            )
            .header("X-CSRFToken", csrf)
            .header("X-FB-LSD", &lsd)
            .header("X-Requested-With", "XMLHttpRequest")
            .header(
                header::REFERER,
                format!("https://www.instagram.com/p/{shortcode}/"),
            );
        if !session_cookies.is_empty() {
            post_req = post_req.header(header::COOKIE, session_cookies.join("; "));
        }
        let response = post_req.form(&form).send().await.map_err(|_| {
            Error::Network(crate::platforms::util::err_graphql_request_failed(
                PlatformId::Instagram,
            ))
        })?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            return Err(Error::RateLimited);
        }
        if !response.status().is_success() {
            return Err(crate::platforms::util::err_graphql_http(
                PlatformId::Instagram,
                response.status().as_u16(),
            ));
        }
        let bytes = read_wreq_body_limited(
            response,
            MAX_BODY_BYTES,
            &crate::platforms::util::err_graphql_read_timeout(PlatformId::Instagram),
            &crate::platforms::util::err_graphql_read_failed(PlatformId::Instagram),
        )
        .await?;
        let payload: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
        let item = payload
            .pointer("/data/xig_polaris_media/if_not_gated_logged_out")
            .filter(|v| v.is_object())
            .ok_or(Error::UpstreamChanged)?;
        parse_v1_post(shortcode, item)
    }

    async fn fetch_embed(&self, shortcode: &str) -> Result<ResolvedPost> {
        for kind in ["p", "reel"] {
            let url = format!("https://www.instagram.com/{kind}/{shortcode}/embed/captioned/");
            let Ok(response) = self
                .client
                .get(&url)
                .header(header::ACCEPT, "text/html")
                .header(header::USER_AGENT, MOBILE_UA)
                .send()
                .await
            else {
                continue;
            };
            if !response.status().is_success() {
                continue;
            }
            let Ok(bytes) = read_wreq_body_limited(
                response,
                MAX_BODY_BYTES,
                crate::i18n::t("platform.instagram.embed_read_timeout"),
                crate::i18n::t("platform.instagram.embed_read_failed"),
            )
            .await
            else {
                continue;
            };
            let html = String::from_utf8_lossy(&bytes);
            if let Some(node) = extract_embed_shortcode_media(&html) {
                return parse_graph_node(shortcode, &node);
            }
        }
        Err(Error::UpstreamChanged)
    }

    async fn fetch_via_ytdlp(&self, shortcode: &str) -> Result<ResolvedPost> {
        let target = Url::parse(&format!("https://www.instagram.com/p/{shortcode}/"))
            .map_err(|_| Error::UpstreamChanged)?;
        let ytdlp_timeout = self
            .timeout
            .saturating_sub(Duration::from_secs(3))
            .max(Duration::from_secs(5));
        let cfg = YtDlpConfig::new()
            .with_metadata_timeout(ytdlp_timeout)
            .with_proxy(self.proxy.clone())
            .with_cookie_header(
                self.cookie.as_ref().map(CookieCredential::as_str),
                "instagram.com",
            );
        let info = ytdlp::fetch_info(&target, &cfg).await?;
        build_post_from_ytdlp(shortcode, info)
    }

    async fn expand_share_link(&self, url: &Url) -> Result<Url> {
        let mut current = url.clone();
        for _ in 0..MAX_REDIRECTS {
            if !is_allowed_instagram_host(&current) {
                return Err(crate::platforms::util::err_redirect_disallowed(
                    PlatformId::Instagram,
                ));
            }
            let response = self
                .client
                .get(current.as_str())
                .send()
                .await
                .map_err(|_| {
                    Error::Network(crate::platforms::util::err_short_url_request_failed(
                        PlatformId::Instagram,
                    ))
                })?;
            if !response.status().is_redirection() {
                if extract_shortcode(&current).is_some() {
                    return Ok(current);
                }
                return Err(Error::UpstreamChanged);
            }
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(Error::UpstreamChanged)?;
            current = current.join(location).map_err(|_| Error::UpstreamChanged)?;
            if current.scheme() == "http" {
                let _ = current.set_scheme("https");
            }
            if !is_allowed_instagram_host(&current) {
                return Err(crate::platforms::util::err_redirect_disallowed(
                    PlatformId::Instagram,
                ));
            }
            if extract_shortcode(&current).is_some() {
                return Ok(current);
            }
        }
        Err(crate::platforms::util::err_redirect_too_many(
            PlatformId::Instagram,
        ))
    }
}

impl PlatformResolver for InstagramResolver {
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
