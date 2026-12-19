//! Network orchestration for public Bilibili videos.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, ACCEPT_LANGUAGE, COOKIE, LOCATION, REFERER, USER_AGENT},
};
use serde_json::Value;
use url::Url;

use crate::{
    Error, Result,
    auth::{CookieCredential, CredentialStatus, cookie_value},
    media::{YtDlpConfig, ytdlp},
    model::{MediaSource, ResolvedPost},
    platforms::{
        PlatformResolver, PlatformSpec,
        util::{
            DEFAULT_RESOLVE_TIMEOUT, ResolverOptions, map_network_error, read_body_limited,
            resolve_with_timeout, resolver_http_client_with_proxy,
        },
    },
    url::{CleanPolicy, clean_tracking_params},
};

use super::{
    SPEC, extract_share_url,
    hosts::USER_AGENT_VALUE,
    parse::{
        build_post_from_view, build_post_from_ytdlp, collect_play_sources, parse_audio_post,
        parse_dynamic_post,
    },
    share::{
        BiliTarget, VideoId, is_short_link_host, page_from_url, parse_target, short_link_hop,
        ytdlp_url,
    },
};

const RESOLVE_TIMEOUT: Duration = DEFAULT_RESOLVE_TIMEOUT;
const MAX_JSON_BYTES: usize = 2 * 1024 * 1024;
const MAX_SHORTLINK_REDIRECTS: usize = 8;
const VIEW_API: &str = "https://api.bilibili.com/x/web-interface/view";
const PLAYURL_API: &str = "https://api.bilibili.com/x/player/playurl";
const BUVID_API: &str = "https://api.bilibili.com/x/frontend/finger/spi";
const DYNAMIC_DETAIL_API: &str = "https://api.bilibili.com/x/polymer/web-dynamic/v1/detail";
const AUDIO_INFO_API: &str = "https://www.bilibili.com/audio/music-service-c/web/song/info";
const AUDIO_URL_API: &str = "https://www.bilibili.com/audio/music-service-c/web/url";

/// Only muxed progressive responses are playable without a separate audio merge step.
const ANON_PLAY_ATTEMPTS: &[(u32, u32)] = &[(1, 80), (1, 64), (1, 32)];
const AUTH_PLAY_ATTEMPTS: &[(u32, u32)] = &[(1, 112), (1, 80), (1, 64), (1, 32)];

#[derive(Clone)]
struct Buvid {
    b3: String,
    b4: String,
}

#[derive(Clone)]
pub struct BilibiliResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
    cookie: Option<CookieCredential>,
    buvid: Arc<Mutex<Option<Buvid>>>,
}

impl std::fmt::Debug for BilibiliResolver {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BilibiliResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .field("cookie", &self.cookie.as_ref().map(|_| "<redacted>"))
            .finish_non_exhaustive()
    }
}

impl BilibiliResolver {
    /// Creates an anonymous resolver with public quality limits.
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    /// Creates a resolver with an optional Cookie header.
    pub fn with_cookie(cookie: impl Into<String>) -> Result<Self> {
        let cookie = cookie.into();
        let cred = CookieCredential::new(cookie)
            .ok_or_else(|| crate::platforms::util::err_cookie_empty("BILIBILI_COOKIE"))?;
        Self::with_options(ResolverOptions::default().with_cookie(Some(cred)))
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(RESOLVE_TIMEOUT);
        let client = resolver_http_client_with_proxy(
            timeout,
            options.proxy.as_ref(),
            &crate::platforms::util::err_http_init(crate::PlatformId::Bilibili),
        )?;
        Ok(Self {
            client,
            timeout,
            proxy: options.proxy,
            cookie: options.cookie,
            buvid: Arc::new(Mutex::new(None)),
        })
    }

    /// Returns the locally inferred credential state.
    pub fn credential_status(&self) -> CredentialStatus {
        match &self.cookie {
            None => CredentialStatus::Absent,
            Some(cookie) => {
                let has_sess = cookie_value(cookie.as_str(), "SESSDATA")
                    .is_some_and(|value| !value.is_empty());
                if has_sess {
                    CredentialStatus::Present
                } else {
                    CredentialStatus::Incomplete
                }
            }
        }
    }

    /// Returns whether API requests include a session cookie.
    pub fn is_authenticated(&self) -> bool {
        matches!(self.credential_status(), CredentialStatus::Present)
    }

    /// Returns a cached anonymous fingerprint, fetching one when missing.
    async fn buvid(&self) -> Option<Buvid> {
        if let Some(buvid) = self
            .buvid
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            return Some(buvid);
        }
        let buvid = self.fetch_buvid().await?;
        *self
            .buvid
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(buvid.clone());
        Some(buvid)
    }

    /// Fetches `buvid3`/`buvid4`; failure only means requests stay anonymous.
    async fn fetch_buvid(&self) -> Option<Buvid> {
        let response = self
            .client
            .get(Url::parse(BUVID_API).ok()?)
            .header(ACCEPT, "application/json")
            .header(REFERER, "https://www.bilibili.com/")
            .header(USER_AGENT, USER_AGENT_VALUE)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let bytes = read_body_limited(response, MAX_JSON_BYTES, |_| Error::UpstreamChanged)
            .await
            .ok()?;
        serde_json::from_slice(&bytes)
            .ok()
            .and_then(|value| parse_buvid(&value))
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(
            url,
            &["bilibili.com", "bilibili.tv", "b23.tv", "bili2233.cn"],
        )?;
        let url = extract_share_url(url.as_str())?;
        self.resolve_share_url(&url).await
    }

    async fn resolve_share_url(&self, url: &Url) -> Result<ResolvedPost> {
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(url),
            &crate::platforms::util::err_resolve_timeout(crate::PlatformId::Bilibili),
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let mut current = clean_tracking_params(url, CleanPolicy::SHARE_PAGE);
        if is_short_link_host(&current) {
            current = self.expand_short_link(current).await?;
        }
        match parse_target(&current)? {
            BiliTarget::Video(id) => {
                let page = page_from_url(&current)?;
                match self.resolve_video_api(&id, page).await {
                    Ok(post) => Ok(post),
                    Err(primary_error) => {
                        if matches!(
                            primary_error,
                            Error::NotFound
                                | Error::UnsupportedUrl
                                | Error::UnsupportedContent(_)
                                | Error::RateLimited
                        ) {
                            return Err(primary_error);
                        }
                        let target = ytdlp_url(&current);
                        self.resolve_via_ytdlp(&target)
                            .await
                            .map_err(|_| primary_error)
                    }
                }
            }
            BiliTarget::Dynamic(dyn_id) => self.resolve_dynamic(&dyn_id).await,
            BiliTarget::Audio(sid) => self.resolve_audio(sid).await,
            BiliTarget::International(intl_url) => self.resolve_via_ytdlp(&intl_url).await,
        }
    }

    async fn resolve_video_api(&self, id: &VideoId, page: Option<usize>) -> Result<ResolvedPost> {
        let view = self.request_view(id).await?;
        build_post_from_view(id, &view, page, self).await
    }

    async fn resolve_dynamic(&self, dyn_id: &str) -> Result<ResolvedPost> {
        let mut endpoint = Url::parse(DYNAMIC_DETAIL_API).map_err(|_| {
            Error::Config(crate::i18n::t("platform.bilibili.dynamic_api_invalid").into())
        })?;
        endpoint
            .query_pairs_mut()
            .append_pair("timezone_offset", "-480")
            .append_pair("id", dyn_id)
            .append_pair("features", "itemOpusStyle");
        // Fresh buvid prevents stale-fingerprint -352 risk control on dynamic endpoints.
        let fresh_buvid = self.fetch_buvid().await;
        let referer = format!("https://t.bilibili.com/{dyn_id}");
        let mut request = self
            .client
            .get(endpoint)
            .header(ACCEPT, "application/json")
            .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
            .header(REFERER, referer)
            .header(USER_AGENT, USER_AGENT_VALUE);
        if let Some(cookie_header) = cookie_header_with_fresh_buvid(
            self.cookie.as_ref().map(CookieCredential::as_str),
            fresh_buvid.as_ref(),
        ) {
            request = request.header(COOKIE, cookie_header);
        }
        let response = request.send().await.map_err(|error| {
            map_network_error(
                &error,
                crate::i18n::t("platform.bilibili.dynamic_request_timeout"),
                crate::i18n::t("platform.bilibili.dynamic_request_failed"),
            )
        })?;
        map_status(response.status())?;
        let bytes = read_body_limited(response, MAX_JSON_BYTES, |error| {
            map_network_error(
                error,
                crate::i18n::t("platform.bilibili.dynamic_read_timeout"),
                crate::i18n::t("platform.bilibili.dynamic_read_failed"),
            )
        })
        .await?;
        let payload: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
        parse_dynamic_post(dyn_id, &payload)
    }

    async fn resolve_audio(&self, sid: u64) -> Result<ResolvedPost> {
        let mut info_url = Url::parse(AUDIO_INFO_API).map_err(|_| {
            Error::Config(crate::i18n::t("platform.bilibili.audio_info_url_invalid").into())
        })?;
        info_url
            .query_pairs_mut()
            .append_pair("sid", &sid.to_string());
        let mut play_url = Url::parse(AUDIO_URL_API).map_err(|_| {
            Error::Config(crate::i18n::t("platform.bilibili.audio_play_url_invalid").into())
        })?;
        play_url
            .query_pairs_mut()
            .append_pair("sid", &sid.to_string());
        let (info_payload, play_payload) =
            tokio::try_join!(self.request_api(info_url), self.request_api(play_url))?;
        parse_audio_post(sid, &info_payload, &play_payload)
    }

    async fn resolve_via_ytdlp(&self, target: &Url) -> Result<ResolvedPost> {
        let ytdlp_timeout = self
            .timeout
            .saturating_sub(Duration::from_secs(3))
            .max(Duration::from_secs(5));
        let mut cfg = YtDlpConfig::new()
            .with_metadata_timeout(ytdlp_timeout)
            .with_proxy(self.proxy.clone());
        // Only send mainland bilibili.com cookies to bilibili.com targets; never leak them to bilibili.tv.
        if is_mainland_bilibili_host(target) {
            cfg = cfg.with_cookie_header(
                self.cookie.as_ref().map(CookieCredential::as_str),
                "bilibili.com",
            );
        }
        let info = ytdlp::fetch_info(target, &cfg).await?;
        build_post_from_ytdlp(target, info)
    }

    async fn expand_short_link(&self, mut current: Url) -> Result<Url> {
        for _ in 0..MAX_SHORTLINK_REDIRECTS {
            if !short_link_hop(&mut current)? {
                return Ok(current);
            }
            let response = self
                .client
                .get(current.clone())
                .header(USER_AGENT, USER_AGENT_VALUE)
                .header(ACCEPT, "*/*")
                .send()
                .await
                .map_err(|error| {
                    map_network_error(
                        &error,
                        crate::i18n::t("platform.bilibili.b23_timeout"),
                        crate::i18n::t("platform.bilibili.b23_expand_failed"),
                    )
                })?;
            if !response.status().is_redirection() {
                return Err(Error::UpstreamChanged);
            }
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or(Error::UpstreamChanged)?;
            current = current.join(location).map_err(|_| Error::UpstreamChanged)?;
            current = clean_tracking_params(&current, CleanPolicy::SHARE_PAGE);
        }
        Err(Error::UpstreamChanged)
    }

    async fn request_view(&self, id: &VideoId) -> Result<Value> {
        let mut endpoint = Url::parse(VIEW_API).map_err(|_| {
            Error::Config(crate::i18n::t("platform.bilibili.view_api_invalid").into())
        })?;
        match id {
            VideoId::Bvid(bvid) => {
                endpoint.query_pairs_mut().append_pair("bvid", bvid);
            }
            VideoId::Aid(aid) => {
                endpoint
                    .query_pairs_mut()
                    .append_pair("aid", &aid.to_string());
            }
        }
        let mut value = self.request_api(endpoint).await?;
        let code = value.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code != 0 {
            return Err(map_view_code(code));
        }
        value
            .get_mut("data")
            .map(Value::take)
            .ok_or(Error::UpstreamChanged)
    }

    /// Returns the best available muxed progressive source and its CDN mirrors.
    pub(super) async fn request_play_sources(
        &self,
        bvid: &str,
        cid: u64,
    ) -> Result<Vec<MediaSource>> {
        let attempts = if self.is_authenticated() {
            AUTH_PLAY_ATTEMPTS
        } else {
            ANON_PLAY_ATTEMPTS
        };
        let mut last_error = None;
        for &(fnval, qn) in attempts {
            match self.request_playurl_raw(bvid, cid, fnval, qn).await {
                Ok(play) => {
                    let sources = collect_play_sources(&play);
                    if !sources.is_empty() {
                        return Ok(sources);
                    }
                }
                Err(error) => {
                    // A definitive answer applies to every remaining combination;
                    // requesting them anyway only deepens risk control.
                    if !should_try_next_quality(&error) {
                        return Err(error);
                    }
                    last_error = Some(error);
                }
            }
        }
        Err(last_error.unwrap_or(Error::MediaUnavailable))
    }

    async fn request_playurl_raw(
        &self,
        bvid: &str,
        cid: u64,
        fnval: u32,
        qn: u32,
    ) -> Result<Value> {
        let mut endpoint = Url::parse(PLAYURL_API).map_err(|_| {
            Error::Config(crate::i18n::t("platform.bilibili.playurl_api_invalid").into())
        })?;
        endpoint
            .query_pairs_mut()
            .append_pair("bvid", bvid)
            .append_pair("cid", &cid.to_string())
            .append_pair("qn", &qn.to_string())
            .append_pair("fnval", &fnval.to_string())
            .append_pair("fourk", "1")
            .append_pair("fnver", "0");
        let mut value = self.request_api(endpoint).await?;
        let code = value.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code != 0 {
            return Err(map_playurl_code(code));
        }
        value
            .get_mut("data")
            .map(Value::take)
            .ok_or(Error::MediaUnavailable)
    }

    async fn request_api(&self, endpoint: Url) -> Result<Value> {
        let buvid = self.buvid().await;
        let mut request = self
            .client
            .get(endpoint)
            .header(ACCEPT, "application/json")
            .header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
            .header(USER_AGENT, USER_AGENT_VALUE)
            .header(REFERER, "https://www.bilibili.com/");
        if let Some(cookie) = cookie_header_with_buvid(
            self.cookie.as_ref().map(CookieCredential::as_str),
            buvid.as_ref(),
        ) {
            request = request.header(COOKIE, cookie);
        }
        let response = request.send().await.map_err(|error| {
            map_network_error(
                &error,
                crate::i18n::t("platform.err.upstream_request_timeout"),
                crate::i18n::t("platform.err.upstream_connect_failed"),
            )
        })?;
        map_status(response.status())?;
        let bytes = read_body_limited(response, MAX_JSON_BYTES, |error| {
            map_network_error(
                error,
                crate::i18n::t("platform.err.upstream_request_timeout"),
                crate::i18n::t("platform.err.upstream_connect_failed"),
            )
        })
        .await?;
        serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)
    }
}

impl PlatformResolver for BilibiliResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        BilibiliResolver::resolve_url(self, url).await
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }
}

fn map_status(status: StatusCode) -> Result<()> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::TOO_MANY_REQUESTS | StatusCode::PRECONDITION_FAILED => Err(Error::RateLimited),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(Error::NotFound),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::LoginRequired),
        _ => Err(crate::platforms::util::err_upstream_http(status.as_u16())),
    }
}

/// Returns whether the quality ladder should try the next combination.
///
/// Only a missing stream or a connection problem is worth another request. A
/// definitive answer (gone, throttled, login required) or a changed payload
/// holds for every remaining combination.
fn should_try_next_quality(error: &Error) -> bool {
    matches!(error, Error::MediaUnavailable | Error::Network(_))
}

fn map_view_code(code: i64) -> Error {
    match code {
        -404 | 62002 => Error::NotFound,
        -101 => Error::LoginRequired,
        -412 | -352 => Error::RateLimited,
        _ => Error::UpstreamChanged,
    }
}

fn map_playurl_code(code: i64) -> Error {
    match code {
        -101 => Error::LoginRequired,
        -404 | 62002 => Error::NotFound,
        -412 | -352 => Error::RateLimited,
        _ => Error::MediaUnavailable,
    }
}

fn parse_buvid(value: &Value) -> Option<Buvid> {
    let data = value.get("data")?;
    let b3 = data
        .get("b_3")
        .and_then(Value::as_str)
        .filter(|value| valid_cookie_value(value))?;
    let b4 = data
        .get("b_4")
        .and_then(Value::as_str)
        .filter(|value| valid_cookie_value(value))?;
    Some(Buvid {
        b3: b3.to_owned(),
        b4: b4.to_owned(),
    })
}

fn valid_cookie_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && !value
            .bytes()
            .any(|byte| byte.is_ascii_control() || matches!(byte, b';' | b' ' | b','))
}

/// Adds missing `buvid3`/`buvid4` values without replacing a configured cookie.
fn cookie_header_with_buvid(cookie: Option<&str>, buvid: Option<&Buvid>) -> Option<String> {
    let Some(buvid) = buvid else {
        return cookie.map(str::to_owned);
    };
    let mut header = cookie
        .unwrap_or_default()
        .trim()
        .trim_end_matches(';')
        .trim_end()
        .to_owned();
    if !cookie_value(&header, "buvid3").is_some_and(|value| !value.is_empty()) {
        if !header.is_empty() {
            header.push_str("; ");
        }
        header.push_str("buvid3=");
        header.push_str(&buvid.b3);
    }
    if !cookie_value(&header, "buvid4").is_some_and(|value| !value.is_empty()) {
        if !header.is_empty() {
            header.push_str("; ");
        }
        header.push_str("buvid4=");
        header.push_str(&buvid.b4);
    }
    (!header.is_empty()).then_some(header)
}

fn is_mainland_bilibili_host(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        let h = host.to_ascii_lowercase();
        h == "bilibili.com" || h.ends_with(".bilibili.com")
    })
}

fn cookie_header_with_fresh_buvid(cookie: Option<&str>, buvid: Option<&Buvid>) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(raw) = cookie {
        for pair in raw.split(';') {
            let trimmed = pair.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((name, _)) = trimmed.split_once('=')
                && matches!(name.trim(), "buvid3" | "buvid4")
            {
                continue;
            }
            parts.push(trimmed.to_owned());
        }
    }
    if let Some(buvid) = buvid {
        parts.push(format!("buvid3={}", buvid.b3));
        parts.push(format!("buvid4={}", buvid.b4));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_buvid_from_finger_response() {
        let value = json!({"code": 0, "data": {"b_3": "B3-value", "b_4": "B4-value"}});
        let buvid = parse_buvid(&value).expect("buvid");
        assert_eq!(buvid.b3, "B3-value");
        assert_eq!(buvid.b4, "B4-value");

        assert!(parse_buvid(&json!({"data": {"b_3": "", "b_4": "x"}})).is_none());
        assert!(parse_buvid(&json!({"data": {"b_3": "a b", "b_4": "x"}})).is_none());
        assert!(parse_buvid(&json!({"code": 0})).is_none());
    }

    #[test]
    fn cookie_header_appends_only_missing_buvid_values() {
        let buvid = Buvid {
            b3: "b3".into(),
            b4: "b4".into(),
        };
        assert_eq!(
            cookie_header_with_buvid(None, Some(&buvid)).as_deref(),
            Some("buvid3=b3; buvid4=b4")
        );
        assert_eq!(
            cookie_header_with_buvid(Some("SESSDATA=sess"), Some(&buvid)).as_deref(),
            Some("SESSDATA=sess; buvid3=b3; buvid4=b4")
        );
        assert_eq!(
            cookie_header_with_buvid(Some("buvid3=existing; SESSDATA=s"), Some(&buvid)).as_deref(),
            Some("buvid3=existing; SESSDATA=s; buvid4=b4")
        );
        assert_eq!(
            cookie_header_with_buvid(Some("SESSDATA=s; "), Some(&buvid)).as_deref(),
            Some("SESSDATA=s; buvid3=b3; buvid4=b4")
        );
        assert_eq!(cookie_header_with_buvid(None, None), None);
    }

    #[test]
    fn risk_control_responses_map_to_rate_limited() {
        assert!(matches!(
            map_status(StatusCode::PRECONDITION_FAILED),
            Err(Error::RateLimited)
        ));
        for code in [-412, -352] {
            assert!(matches!(map_view_code(code), Error::RateLimited));
            assert!(matches!(map_playurl_code(code), Error::RateLimited));
        }
    }

    #[test]
    fn definitive_api_codes_keep_their_errors() {
        assert!(matches!(map_view_code(-404), Error::NotFound));
        assert!(matches!(map_view_code(62002), Error::NotFound));
        assert!(matches!(map_view_code(-101), Error::LoginRequired));
        assert!(matches!(map_view_code(1), Error::UpstreamChanged));
        assert!(matches!(map_playurl_code(1), Error::MediaUnavailable));
    }

    #[test]
    fn quality_ladder_stops_on_definitive_errors() {
        // -412/-352 risk control answers are throttling, not a quality miss.
        for code in [-412, -352, -101, -404, 62002] {
            assert!(
                !should_try_next_quality(&map_playurl_code(code)),
                "playurl code {code}"
            );
        }
        for error in [
            Error::UpstreamChanged,
            Error::Config(String::new()),
            Error::UnsupportedUrl,
        ] {
            assert!(!should_try_next_quality(&error), "{error:?}");
        }
    }

    #[test]
    fn quality_ladder_continues_only_for_missing_streams_and_network_errors() {
        assert!(should_try_next_quality(&Error::MediaUnavailable));
        assert!(should_try_next_quality(&Error::Network(
            "上游回傳 HTTP 500".into()
        )));
    }
}
