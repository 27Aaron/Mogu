//! Anonymous visitor cookie for public Weibo API requests.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, CONTENT_TYPE, REFERER, USER_AGENT},
};
use serde_json::Value;
use tokio::sync::Mutex;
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
/// How long a visitor cookie is reused before it is fetched again. Upstream
/// does not publish a lifetime, so this stays short; a cookie that is rejected
/// early is dropped by [`VisitorCache::invalidate`].
const CACHE_TTL: Duration = Duration::from_secs(10 * 60);

struct Entry {
    cookie: String,
    fetched_at: Instant,
}

impl Entry {
    fn is_fresh_at(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.fetched_at) < CACHE_TTL
    }
}

/// Short-lived cache for the anonymous visitor cookie, shared by every clone
/// of a resolver. The lock is held across a fetch, so concurrent resolves that
/// hit the visitor wall share a single `genvisitor` + `incarnate` round trip.
///
/// The cookie is a credential: this type deliberately has no `Debug` impl and
/// its value must never reach logs or errors.
#[derive(Clone, Default)]
pub(super) struct VisitorCache {
    entry: Arc<Mutex<Option<Entry>>>,
}

impl VisitorCache {
    /// Returns the cached cookie if still fresh, without performing network I/O.
    pub(super) async fn get_cached(&self) -> Option<String> {
        let entry = self.entry.lock().await;
        fresh_cookie(entry.as_ref(), Instant::now())
    }

    /// Returns the cached cookie while it is fresh and fetches one otherwise.
    /// The flag reports whether the cookie came from the cache.
    pub(super) async fn get_or_fetch(&self, client: &Client) -> Result<(String, bool)> {
        let mut entry = self.entry.lock().await;
        if let Some(cached_cookie) = fresh_cookie(entry.as_ref(), Instant::now()) {
            return Ok((cached_cookie, true));
        }
        *entry = None;
        let cookie = fetch_cookie(client).await?;
        *entry = Some(Entry {
            cookie: cookie.clone(),
            fetched_at: Instant::now(),
        });
        Ok((cookie, false))
    }

    /// Drops the cached cookie only if it still matches the rejected value,
    /// so a stale failure cannot evict a cookie freshly fetched by another task.
    pub(super) async fn invalidate(&self, rejected: &str) {
        let mut entry = self.entry.lock().await;
        if entry
            .as_ref()
            .is_some_and(|current| current.cookie == rejected)
        {
            *entry = None;
        }
    }

    /// Seeds the cache without a network round trip. Test-only.
    #[cfg(test)]
    pub(super) fn store_for_test(&self, value: &str, fetched_at: Instant) {
        *self.entry.try_lock().expect("uncontended test lock") = Some(Entry {
            cookie: value.to_owned(),
            fetched_at,
        });
    }
}

/// Returns the cached cookie when it is younger than [`CACHE_TTL`].
fn fresh_cookie(entry: Option<&Entry>, now: Instant) -> Option<String> {
    entry
        .filter(|entry| entry.is_fresh_at(now))
        .map(|entry| entry.cookie.clone())
}

pub(super) async fn fetch_cookie(client: &Client) -> Result<String> {
    tokio::time::timeout(VISITOR_TIMEOUT, fetch_cookie_inner(client))
        .await
        .map_err(|_| Error::Network(crate::i18n::t("platform.weibo.visitor_timeout").into()))?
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
        .map_err(|error| {
            map_network_error(
                &error,
                crate::i18n::t("platform.weibo.visitor_timeout"),
                &crate::platforms::util::err_connect_failed(crate::PlatformId::Weibo),
            )
        })?;
    map_status(response.status())?;
    let bytes = read_body_limited(response, MAX_VISITOR_BYTES, |error| {
        map_network_error(
            error,
            crate::i18n::t("platform.weibo.visitor_timeout"),
            &crate::platforms::util::err_connect_failed(crate::PlatformId::Weibo),
        )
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
        .map_err(|error| {
            map_network_error(
                &error,
                crate::i18n::t("platform.weibo.visitor_timeout"),
                &crate::platforms::util::err_connect_failed(crate::PlatformId::Weibo),
            )
        })?;
    map_status(response.status())?;
    let (set_sub, set_subp) = set_cookies(&response);
    let bytes = read_body_limited(response, MAX_VISITOR_BYTES, |error| {
        map_network_error(
            error,
            crate::i18n::t("platform.weibo.visitor_timeout"),
            &crate::platforms::util::err_connect_failed(crate::PlatformId::Weibo),
        )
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
    let raw = format!("SUB={sub}; SUBP={subp}");
    crate::auth::CookieCredential::new(raw)
        .map(|cred| cred.as_str().to_owned())
        .ok_or(Error::UpstreamChanged)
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
        status => Err(crate::platforms::util::err_upstream_http(status.as_u16())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "SUB=sample-sub; SUBP=sample-subp";

    fn entry(fetched_at: Instant) -> Entry {
        Entry {
            cookie: SAMPLE.to_owned(),
            fetched_at,
        }
    }

    fn later(from: Instant, by: Duration) -> Instant {
        from.checked_add(by).expect("test instant must be in range")
    }

    #[test]
    fn cached_cookie_is_fresh_only_within_the_ttl() {
        let now = Instant::now();
        assert_eq!(
            fresh_cookie(Some(&entry(now)), now).as_deref(),
            Some(SAMPLE)
        );
        assert_eq!(
            fresh_cookie(
                Some(&entry(now)),
                later(now, CACHE_TTL - Duration::from_secs(1))
            )
            .as_deref(),
            Some(SAMPLE)
        );
        // Reaching the TTL exactly already counts as expired.
        assert!(fresh_cookie(Some(&entry(now)), later(now, CACHE_TTL)).is_none());
        assert!(fresh_cookie(None, now).is_none());
    }

    #[tokio::test]
    async fn clones_share_one_cache_and_invalidate_clears_it() {
        let cache = VisitorCache::default();
        cache.store_for_test(SAMPLE, Instant::now());
        let clone = cache.clone();
        let now = Instant::now();

        // Both handles observe the same stored entry.
        assert_eq!(
            fresh_cookie(cache.entry.lock().await.as_ref(), now).as_deref(),
            Some(SAMPLE)
        );
        assert_eq!(
            fresh_cookie(clone.entry.lock().await.as_ref(), now).as_deref(),
            Some(SAMPLE)
        );

        // Invalidating a different cookie leaves the fresher entry intact.
        cache.invalidate("SUB=other; SUBP=other").await;
        assert_eq!(
            fresh_cookie(clone.entry.lock().await.as_ref(), now).as_deref(),
            Some(SAMPLE)
        );

        cache.invalidate(SAMPLE).await;

        assert!(fresh_cookie(clone.entry.lock().await.as_ref(), now).is_none());
        assert!(fresh_cookie(cache.entry.lock().await.as_ref(), now).is_none());
    }
}
