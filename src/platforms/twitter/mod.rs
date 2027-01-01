use std::borrow::Cow;

use reqwest::Client;
use url::Url;

use crate::cookie::{cookie_value, normalized_opt};
use crate::error::{Error, Result};
use crate::http::{api_client, send_limited, with_headers};
use crate::json::{Json, find_bytes_anchored, pick};
use crate::model::{MediaItem, PlatformId, Post, dedupe_media};
use crate::platforms::{ParseRequest, impl_platform};
use crate::url as u;

const HOSTS: &str = "x.com www.x.com mobile.x.com m.x.com twitter.com www.twitter.com mobile.twitter.com m.twitter.com fixupx.com www.fixupx.com fxtwitter.com www.fxtwitter.com vxtwitter.com www.vxtwitter.com";
const BEARER: &str = "Bearer AAAAAAAAAAAAAAAAAAAAANRILgAAAAAAnNwIzUejRCOuH5E6I8xnZz4puTs%3D1Zv7ttfk8LF81IUq16cHjhLTvJu4FA33AGWWjCpTnA";
const QUERY_ID: &str = "kPLTRmMnzbPTv70___D06w";
const FEATURES: &str = r#"{"creator_subscriptions_tweet_preview_api_enabled":true,"communities_web_enable_tweet_community_results_fetch":true,"c9s_tweet_anatomy_moderator_badge_enabled":true,"tweetypie_unmention_optimization_enabled":true,"responsive_web_edit_tweet_api_enabled":true,"graphql_is_translatable_rweb_tweet_is_translatable_enabled":true,"view_counts_everywhere_api_enabled":true,"longform_notetweets_consumption_enabled":true,"responsive_web_twitter_article_tweet_consumption_enabled":true,"tweet_awards_web_tipping_enabled":false,"creator_subscriptions_quote_tweet_preview_enabled":false,"freedom_of_speech_not_reach_fetch_enabled":true,"standardized_nudges_misinfo":true,"tweet_with_visibility_results_prefer_gql_limited_actions_policy_enabled":true,"tweet_with_visibility_results_prefer_gql_media_interstitial_enabled":false,"rweb_video_timestamps_enabled":true,"longform_notetweets_rich_text_read_enabled":true,"longform_notetweets_inline_media_enabled":true,"rweb_tipjar_consumption_enabled":true,"responsive_web_graphql_exclude_directive_enabled":true,"verified_phone_label_enabled":false,"responsive_web_graphql_skip_user_profile_image_extensions_enabled":false,"responsive_web_graphql_timeline_navigation_enabled":true,"responsive_web_enhance_cards_enabled":false}"#;
const FIELD_TOGGLES: &str = r#"{"withArticleRichContentState":true,"withArticlePlainText":false}"#;

pub mod link {
    pub use super::{TweetTarget, extract, normalize};
}
pub mod api {
    pub use super::fetch_tweet;
}
pub mod parse {
    pub use super::{is_reviewed_media_host, parse_tweet};
}

#[derive(Debug, Default)]
pub struct TwitterPlatform;
impl_platform!(
    TwitterPlatform,
    PlatformId::Twitter,
    &["视频", "图文"],
    "https://x.com",
    resolve_tw
);

async fn resolve_tw(_: &TwitterPlatform, url: Url, req: &ParseRequest) -> Result<Post> {
    let t = normalize(&url)?;
    let raw = fetch_tweet(&api_client(req.proxy.clone())?, &t.id, req.cookie.clone()).await?;
    parse_tweet(&raw, &t.url, &t.id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TweetTarget {
    pub id: String,
    pub url: Url,
}

#[inline]
pub(crate) fn valid_parts(h: &str, p: &str) -> bool {
    u::host_matches(h, HOSTS, "") && parse_path(p).is_some()
}
pub fn extract(input: &str) -> Result<Url> {
    u::extract_with(input, normalize, |t| t.url)
}

pub fn normalize(url: &Url) -> Result<TweetTarget> {
    let bad = || Error::UnsupportedUrl(url.to_string());
    let host = u::validate_http_url(url)?;
    let (user, id) = u::host_matches(host, HOSTS, "")
        .then(|| parse_path(url.path()))
        .flatten()
        .ok_or_else(bad)?;
    let url = Url::parse(&format!(
        "https://x.com/{}/status/{id}",
        user.unwrap_or("i")
    ))
    .map_err(|_| bad())?;
    Ok(TweetTarget { id: id.into(), url })
}

fn parse_path(path: &str) -> Option<(Option<&str>, &str)> {
    let (mut it, mut first, mut idx) = (path.split('/').filter(|s| !s.is_empty()), None, 0);
    while let Some(seg) = it.next() {
        if idx == 0 {
            first = Some(seg);
        }
        if seg.eq_ignore_ascii_case("status") {
            let id = it
                .next()
                .filter(|s| (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))?;
            let user = first.filter(|&u| {
                idx == 1
                    && !u.eq_ignore_ascii_case("i")
                    && (1..=15).contains(&u.len())
                    && u.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            });
            return Some((user, id));
        }
        idx += 1;
    }
    None
}

pub async fn fetch_tweet(c: &Client, id: &str, ck: Option<String>) -> Result<Vec<u8>> {
    let env = |k| {
        std::env::var(k)
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let qid = env("PRISM_TWITTER_QUERY_ID").unwrap_or_else(|| QUERY_ID.into());
    let vars = format!(
        r#"{{"tweetId":"{id}","withCommunity":false,"includePromotedContent":false,"withVoice":false}}"#
    );
    let base = format!("https://api.twitter.com/graphql/{qid}/TweetResultByRestId");
    let params = [
        ("variables", vars.as_str()),
        ("features", FEATURES),
        ("fieldToggles", FIELD_TOGGLES),
    ];
    let url = Url::parse_with_params(&base, params).map_err(|_| Error::UpstreamChanged)?;
    let bearer = match env("PRISM_TWITTER_BEARER") {
        Some(v) if v.starts_with("Bearer ") => v,
        Some(v) => format!("Bearer {v}"),
        None => BEARER.into(),
    };
    let ck = normalized_opt(ck.as_deref());
    let h = [
        ("accept", "*/*"),
        ("accept-language", "zh-CN,zh;q=0.9"),
        ("authorization", &bearer),
        ("content-type", "application/json"),
        ("x-twitter-active-user", "yes"),
        ("x-twitter-client-language", "zh-cn"),
    ];
    let mut r = with_headers(c.get(url), &h, ck.as_deref());
    if let Some(csrf) = ck.as_deref().and_then(|c| cookie_value(c, "ct0")) {
        r = r.header("x-csrf-token", csrf);
    }
    send_limited(r, true).await
}

pub fn is_reviewed_media_host(h: &str) -> bool {
    u::host_matches(h, "pbs.twimg.com video.twimg.com", "")
}
fn norm_m(r: &str, base: &Url) -> Option<String> {
    u::normalize_media_url(r, base, is_reviewed_media_host)
}

pub fn parse_tweet(payload: &[u8], raw_url: &Url, id: &str) -> Result<Post> {
    let root = Json::parse_object(payload).ok_or(Error::UpstreamChanged)?;
    if find_bytes_anchored(payload, b"\"errors\"", 2).is_some() {
        let err = root.get("errors").first();
        if err.is_some() {
            let msg = err.str("message").unwrap_or_default();
            let low = msg.to_ascii_lowercase();
            return Err(
                if low.contains("not found") || low.contains("does not exist") {
                    Error::NotFound
                } else if low.contains("suspended") || low.contains("withheld") {
                    Error::ContentUnavailable(msg.into_owned())
                } else {
                    Error::UpstreamChanged
                },
            );
        }
    }
    let res = root.get("data").get("tweetResult").get("result");
    if !res.is_obj() {
        return Err(Error::NotFound);
    }
    let [tn, reason, inner, rl, rid, rn, rc, rrt, rqt] = pick!(
        res,
        "__typename reason tweet legacy rest_id note_tweet core retweeted_status_result quoted_status_result"
    );
    if tn.as_str().as_deref() == Some("TweetTombstone") {
        return Err(Error::ContentUnavailable(
            "该推文受限制，需要登录或保存 Cookie 后查看".into(),
        ));
    }
    let [tl, tid, tnote, tc] = if inner.is_obj() {
        pick!(inner, "legacy rest_id note_tweet core")
    } else {
        [rl, rid, rn, rc]
    };
    let Some(leg) = tl.or(rl).obj() else {
        return Err(match reason.as_str().as_deref() {
            Some("Protected") => Error::ContentUnavailable("该账号已保护，无法查看".into()),
            Some("Suspended") => Error::ContentUnavailable("该账号已被冻结".into()),
            Some("BounceDeleted") => {
                Error::ContentUnavailable("该推文违反 X 规则，已被移除".into())
            }
            Some(r) if r.eq_ignore_ascii_case("NotFound") => Error::NotFound,
            Some(r) => Error::ContentUnavailable(format!("推文不可用: {r}")),
            None => Error::UpstreamChanged,
        });
    };
    let [ft, tt, ents, ext, lrt, lqt] = pick!(
        leg,
        "full_text text entities extended_entities retweeted_status_result quoted_status_result"
    );
    let [nt, ne] = pick!(
        tnote.or(rn).get("note_tweet_results").get("result"),
        "text entity_set"
    );
    let full = nt
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| ft.as_str())
        .or_else(|| tt.as_str())
        .unwrap_or_default();
    let (mut text, ext_m) = (Cow::Borrowed(full.as_ref()), ext.get("media"));
    let (marr, url_arrs) = if ext_m.first().is_some() {
        (ext_m, None)
    } else {
        let ([em, eu], [nm, nu]) = (pick!(ents, "media urls"), pick!(ne, "media urls"));
        let m = if em.first().is_some() {
            em
        } else if nm.first().is_some() {
            nm
        } else {
            Json::NONE
        };
        (m, Some([eu, nu]))
    };
    let mut media = if marr.is_some() {
        collect_media(marr, raw_url, Some(&mut text))?
    } else {
        Vec::new()
    };
    let url_arrs = if !text.contains("://") {
        [Json::NONE, Json::NONE]
    } else {
        url_arrs.unwrap_or_else(|| [ents.get("urls"), ne.get("urls")])
    };
    let content = finish_text(text, url_arrs);
    if media.is_empty() {
        for cand in [lrt, rrt, lqt, rqt]
            .into_iter()
            .map(|x| x.get("result"))
            .filter(|v| v.is_obj())
        {
            media = fallback_media(cand, raw_url, 1)?;
            if !media.is_empty() {
                break;
            }
        }
    }
    dedupe_media(&mut media);
    if content.is_empty() && media.is_empty() {
        return Err(Error::MediaUnavailable);
    }
    let tid = tid.non_empty().unwrap_or_else(|| id.to_owned());
    let author = extract_author(tc).or_else(|| extract_author(rc));
    Ok(Post::build(
        PlatformId::Twitter,
        tid,
        content,
        raw_url.to_string(),
        author,
        media,
    ))
}

fn fallback_media(res: Json<'_>, base: &Url, depth: usize) -> Result<Vec<MediaItem>> {
    if depth > 2 {
        return Ok(Vec::new());
    }
    let Some(leg) = res.get("tweet").obj().unwrap_or(res).get("legacy").obj() else {
        return Ok(Vec::new());
    };
    let [ext, ent, rt, qt] = pick!(
        leg,
        "extended_entities entities retweeted_status_result quoted_status_result"
    );
    if let Some(a) = [ext, ent]
        .into_iter()
        .map(|c| c.get("media"))
        .find(|a| a.first().is_some())
    {
        let m = collect_media(a, base, None)?;
        if !m.is_empty() {
            return Ok(m);
        }
    }
    let next = rt.or(qt).get("result");
    if next.is_obj() {
        fallback_media(next, base, depth + 1)
    } else {
        Ok(Vec::new())
    }
}

fn collect_media(
    arr: Json<'_>,
    base: &Url,
    mut text: Option<&mut Cow<'_, str>>,
) -> Result<Vec<MediaItem>> {
    let mut out = Vec::new();
    for item in arr.elems() {
        let [kind, su, raw, info, vi] =
            pick!(item, "type url media_url_https original_info video_info");
        if let Some(t) = text.as_deref_mut()
            && let Some(u) = su.as_str().filter(|s| !s.is_empty())
            && t.contains(u.as_ref())
        {
            *t = Cow::Owned(t.replace(u.as_ref(), ""));
        }
        let [w, h] = pick!(info, "width height");
        let (w, h, rm) = (
            w.u32_or0(),
            h.u32_or0(),
            raw.as_str().filter(|s| !s.trim().is_empty()),
        );
        match kind.as_str().as_deref().unwrap_or("") {
            "photo" => {
                let raw = rm.ok_or(Error::UpstreamChanged)?;
                if let Some(n) = norm_m(&raw, base) {
                    out.push(MediaItem::image(
                        with_size_param(&n, "orig"),
                        Some(with_size_param(&n, "small")),
                        w,
                        h,
                    ));
                }
            }
            k @ ("video" | "animated_gif") => {
                let [vars, dur_ms] = pick!(
                    vi.obj().ok_or(Error::UpstreamChanged)?,
                    "variants duration_millis"
                );
                let Some((p, baks)) = select_mp4(vars, base) else {
                    continue;
                };
                let th = rm
                    .as_deref()
                    .and_then(|r| sized_media_url(r, base, "medium"));
                let dur = dur_ms
                    .as_u64()
                    .filter(|&d| d > 0)
                    .map(|d| d as f64 / 1000.0);
                let mut m = if k == "animated_gif" {
                    MediaItem::gif(p, th, w, h)
                } else {
                    MediaItem::video(p, th, w, h, dur, vec![])
                };
                m.backup_urls = baks;
                out.push(m);
            }
            _ => {}
        }
    }
    Ok(out)
}

fn select_mp4(variants: Json<'_>, base: &Url) -> Option<(String, Vec<String>)> {
    let mut mp4s: Vec<(u64, String)> = Vec::new();
    for v in variants.elems() {
        let [raw, ct, br, br2] = pick!(v, "url content_type bitrate bit_rate");
        let Some(raw) = raw.as_str() else { continue };
        let ct = ct.as_str().unwrap_or_default();
        if !(ct.eq_ignore_ascii_case("video/mp4") || (ct.is_empty() && raw.contains(".mp4"))) {
            continue;
        }
        if let Some(u) = norm_m(&raw, base)
            && !mp4s.iter().any(|(_, e)| *e == u)
        {
            mp4s.push((br.or(br2).as_u64().unwrap_or(0), u));
        }
    }
    if mp4s.iter().any(|(br, _)| *br > 0) {
        u::rank_urls(mp4s)
    } else {
        let (_, p) = mp4s.pop()?;
        Some((p, mp4s.into_iter().rev().map(|(_, u)| u).collect()))
    }
}

fn extract_author(core: Json<'_>) -> Option<String> {
    let [n, h] = pick!(
        core.get("user_results").get("result").get("legacy"),
        "name screen_name"
    );
    match (
        n.as_str().filter(|s| !s.is_empty()),
        h.as_str().filter(|s| !s.is_empty()),
    ) {
        (Some(n), Some(h)) => Some(format!("{n} (@{h})")),
        (None, Some(h)) => Some(format!("@{h}")),
        (Some(n), None) => Some(n.into_owned()),
        (None, None) => None,
    }
}

fn finish_text(mut text: Cow<'_, str>, url_arrs: [Json<'_>; 2]) -> String {
    for arr in url_arrs {
        for e in arr.elems() {
            let [s, exp, disp] = pick!(e, "url expanded_url display_url");
            if let Some(s) = s.as_str()
                && let Some(exp) = exp.or(disp).as_str()
                && exp != s
                && text.contains(s.as_ref())
            {
                text = Cow::Owned(text.replace(s.as_ref(), &exp));
            }
        }
    }
    u::decode_html_entities(&u::normalize_newlines(&text))
        .trim()
        .to_owned()
}

fn with_size_param(s: &str, size: &str) -> String {
    let Some(q) = s.find('?') else {
        return [s, "?name=", size].concat();
    };
    let mut out = String::with_capacity(s.len() + size.len() + 6);
    out.push_str(&s[..=q]);
    for p in s[q + 1..]
        .split('&')
        .filter(|p| !p.is_empty() && *p != "name" && !p.starts_with("name="))
    {
        out.push_str(p);
        out.push('&');
    }
    out.push_str("name=");
    out.push_str(size);
    out
}

fn sized_media_url(raw: &str, base: &Url, size: &str) -> Option<String> {
    Some(with_size_param(&norm_m(raw, base)?, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twitter_helpers_and_links() {
        let base = Url::parse("https://x.com/NASA/status/2138009661886365950").unwrap();
        let sz = |u, s| sized_media_url(u, &base, s);
        assert_eq!(
            sz("https://pbs.twimg.com/media/a.jpg", "orig").as_deref(),
            Some("https://pbs.twimg.com/media/a.jpg?name=orig")
        );
        assert_eq!(
            sz(
                "https://pbs.twimg.com/media/a.jpg?format=jpg&name=big",
                "small"
            )
            .as_deref(),
            Some("https://pbs.twimg.com/media/a.jpg?format=jpg&name=small")
        );
        assert!(sz("https://evil.example.com/a.jpg", "orig").is_none());
        let m = Json::parse_object(br#"{"m":[{"url":"https://t.co/media"}]}"#)
            .unwrap()
            .get("m");
        let e = Json::parse_object(
            br#"{"urls":[{"url":"https://t.co/abc","expanded_url":"https://example.com/a"}]}"#,
        )
        .unwrap()
        .get("urls");
        let mut txt = Cow::Borrowed("Hello &amp; https://t.co/abc https://t.co/media");
        let _ = collect_media(m, &base, Some(&mut txt));
        assert_eq!(
            finish_text(txt, [e, Json::NONE]),
            "Hello & https://example.com/a"
        );
        let exp = "https://x.com/NASA/status/2138009661886365950";
        for u in "https://x.com/NASA/status/2138009661886365950 https://twitter.com/NASA/status/2138009661886365950 https://mobile.twitter.com/NASA/status/2138009661886365950 https://fixupx.com/NASA/status/2138009661886365950 https://fxtwitter.com/NASA/status/2138009661886365950 https://vxtwitter.com/NASA/status/2138009661886365950 https://x.com/NASA/status/2138009661886365950/photo/1 https://x.com/NASA/status/2138009661886365950?s=20&t=tracking http://twitter.com/NASA/status/2138009661886365950".split_whitespace() {
            assert_eq!(extract(u).unwrap().as_str(), exp, "{u}");
        }
        let ok = "\
https://x.com/i/status/2138009661886365950=>https://x.com/i/status/2138009661886365950
https://x.com/i/web/status/2138009661886365950=>https://x.com/i/status/2138009661886365950
看看这个 https://x.com/NASA/status/2137866262650687852。=>https://x.com/NASA/status/2137866262650687852";
        let bad = "https://evilx.com/NASA/status/2138009661886365950 https://x.com.evil.test/NASA/status/2138009661886365950 https://example.com/NASA/status/2138009661886365950 https://x.com/NASA https://x.com/NASA/status/not-a-number https://x.com/i/article/1234567890";
        u::check_links(
            extract,
            is_reviewed_media_host,
            "pbs.twimg.com video.twimg.com",
            "pbs.twimg.com.evil.test evil.example.com",
            ok,
            bad,
        );
    }
}
