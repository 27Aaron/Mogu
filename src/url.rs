use std::borrow::Cow;

use url::Url;

use crate::error::{Error, Result};

pub fn extract_url_candidates(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    scan_url_candidates(input, |s, sch| {
        out.push(if sch {
            s.to_owned()
        } else {
            format!("https://{s}")
        });
        true
    });
    out
}

pub(crate) fn scan_url_candidates<'a>(
    input: &'a str,
    mut visit: impl FnMut(&'a str, bool) -> bool,
) {
    let (b, mut i) = (input.as_bytes(), 0);
    while i < b.len() {
        if !b[i].is_ascii_alphanumeric() && b[i] != b'-' {
            i += 1;
            continue;
        }
        let r = &b[i..];
        let slen = if r.len() >= 8 && r[..8].eq_ignore_ascii_case(b"https://") {
            8
        } else if r.len() >= 7 && r[..7].eq_ignore_ascii_case(b"http://") {
            7
        } else {
            0
        };
        let (end, ok) = if slen > 0 {
            (scan_end(input, i + slen), true)
        } else {
            let (mut j, mut dots, mut ls) = (i, 0, i);
            while j < b.len() {
                if b[j].is_ascii_alphanumeric() || b[j] == b'-' {
                    j += 1;
                } else if b[j] == b'.' && j > ls {
                    dots += 1;
                    j += 1;
                    ls = j;
                } else {
                    break;
                }
            }
            let he = if j == ls && j > i { j - 1 } else { j };
            let valid = dots > 0
                && b[i..he].iter().rposition(|&c| c == b'.').is_some_and(|d| {
                    he - (i + d + 1) >= 2 && b[i + d + 1..he].iter().all(u8::is_ascii_alphabetic)
                });
            if !valid {
                i = j.max(i + 1);
                continue;
            }
            (
                if b.get(he) == Some(&b'/') {
                    scan_end(input, he + 1)
                } else {
                    he
                },
                false,
            )
        };
        let c = trim_punct(&input[i..end]);
        if c.len() > slen && !visit(c, ok) {
            return;
        }
        i = end;
    }
}

#[inline]
fn scan_end(input: &str, mut i: usize) -> usize {
    let b = input.as_bytes();
    while i < b.len() {
        let c = b[i];
        if c < 0x80 {
            if c <= 0x20 || b"<>\"'`".contains(&c) {
                return i;
            }
            i += 1;
        } else if (c == 0xE3 && b.get(i + 1) == Some(&0x80))
            || (c == 0xEF && b.get(i + 1).is_some_and(|&x| (0xBC..=0xBF).contains(&x)))
        {
            return i;
        } else {
            let ch = input[i..].chars().next().unwrap();
            if ch.is_whitespace() {
                return i;
            }
            i += ch.len_utf8();
        }
    }
    b.len()
}

#[inline]
fn trim_punct(mut s: &str) -> &str {
    while let Some(&last) = s.as_bytes().last() {
        let n = if last < 0x80 && b".,;:!?)]}>".contains(&last) {
            1
        } else if last >= 0x80
            && let Some(ch) = s.chars().next_back()
            && "，。；：！？）】》」』”’".contains(ch)
        {
            ch.len_utf8()
        } else {
            break;
        };
        s = &s[..s.len() - n];
    }
    s
}

#[inline]
pub(crate) fn split_candidate(slice: &str, has_scheme: bool) -> (&str, &str, &str) {
    let k = if !has_scheme {
        0
    } else if matches!(slice.as_bytes().get(4), Some(b's' | b'S')) {
        8
    } else {
        7
    };
    let rest = slice.get(k..).unwrap_or("");
    let nf = rest.split('#').next().unwrap_or(rest);
    let (bq, q) = nf.split_once('?').unwrap_or((nf, ""));
    bq.find('/')
        .map_or((bq, "/", q), |i| (&bq[..i], &bq[i..], q))
}

pub(crate) fn parse_candidate_url(s: &str, sch: bool) -> Option<Url> {
    if sch {
        Url::parse(s).ok()
    } else {
        Url::parse(&format!("https://{s}")).ok()
    }
}

pub(crate) fn extract_with<T>(
    input: &str,
    norm: fn(&Url) -> Result<T>,
    into: fn(T) -> Url,
) -> Result<Url> {
    let mut found = None;
    scan_url_candidates(input, |s, sch| {
        found = parse_candidate_url(s, sch)
            .and_then(|u| norm(&u).ok())
            .map(into);
        found.is_none()
    });
    found.ok_or_else(|| unsupported_preview(input))
}

pub(crate) fn unsupported_preview(input: &str) -> Error {
    Error::UnsupportedUrl(input.trim().chars().take(60).collect())
}

pub(crate) fn validate_http_url(url: &Url) -> Result<&str> {
    let ok = matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && !url.port().is_some_and(|p| p != 443);
    ok.then(|| {
        url.host_str()
            .filter(|h| !h.is_empty() && !h.ends_with('.'))
    })
    .flatten()
    .ok_or_else(|| Error::UnsupportedUrl(url.to_string()))
}

#[inline]
pub(crate) fn host_matches(host: &str, exact: &str, suffixes: &str) -> bool {
    let h = host.trim_end_matches('.');
    exact
        .split_ascii_whitespace()
        .any(|e| h.eq_ignore_ascii_case(e))
        || suffixes.split_ascii_whitespace().any(|s| {
            h.eq_ignore_ascii_case(s)
                || (h.len() > s.len()
                    && h.as_bytes()[h.len() - s.len() - 1] == b'.'
                    && h[h.len() - s.len()..].eq_ignore_ascii_case(s))
        })
}

pub(crate) fn normalize_media_url(
    raw: &str,
    base: &Url,
    allow: fn(&str) -> bool,
) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 4096 {
        return None;
    }
    if let Some(rest) = raw.strip_prefix("https://")
        && let Some((h, a)) = rest.find('/').map(|i| (&rest[..i], &rest[i..]))
        && !h.is_empty()
        && !h.ends_with('.')
        && h.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && !a.contains('#')
        && !a.contains("/.")
        && a.bytes()
            .all(|b| (0x21..=0x7E).contains(&b) && !b"\\<>\"`".contains(&b))
    {
        return allow(h).then(|| raw.to_owned());
    }
    let ci = |p: &str| {
        raw.get(..p.len())
            .is_some_and(|x| x.eq_ignore_ascii_case(p))
    };
    if ci("data:") || ci("javascript:") {
        return None;
    }
    let mut u = if raw.starts_with("//") {
        Url::parse(&format!("https:{raw}")).ok()?
    } else if ci("http://") || ci("https://") {
        Url::parse(raw).ok()?
    } else {
        base.join(raw).ok()?
    };
    if u.scheme() == "http" {
        u.set_scheme("https").ok()?;
    }
    u.set_fragment(None);
    let h = u.host_str()?;
    let ok = u.scheme() == "https"
        && u.port_or_known_default() == Some(443)
        && u.username().is_empty()
        && u.password().is_none()
        && !h.ends_with('.')
        && allow(h);
    ok.then(|| u.into())
}

pub(crate) fn query_param<'a>(q: &'a str, key: &str) -> Option<&'a str> {
    let mut found = None;
    for (k, v) in q.split('&').filter_map(|p| p.split_once('=')) {
        if k == key {
            if found.is_some() || v.is_empty() {
                return None;
            }
            found = Some(v);
        }
    }
    found
}

pub(crate) fn valid_short_code(c: &str) -> bool {
    (1..=64).contains(&c.len())
        && c.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(crate) fn first_line(text: &str) -> String {
    let Some(line) = text.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return String::new();
    };
    let (mut out, mut n) = (String::with_capacity(line.len().min(300)), 0);
    for w in line.split_whitespace() {
        if n >= 100 {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
            n += 1;
        }
        for ch in w.chars().take(100 - n) {
            out.push(ch);
            n += 1;
        }
    }
    out
}

pub(crate) fn normalize_newlines(t: &str) -> Cow<'_, str> {
    if t.as_bytes().contains(&b'\r') {
        Cow::Owned(t.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(t)
    }
}

pub(crate) fn decode_html_entities(input: &str) -> Cow<'_, str> {
    if !input.as_bytes().contains(&b'&') {
        return Cow::Borrowed(input);
    }
    let (mut out, mut rest) = (String::with_capacity(input.len()), input);
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let hit = [
            ("&amp;", "&"),
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&quot;", "\""),
            ("&#39;", "'"),
            ("&#x27;", "'"),
            ("&nbsp;", " "),
        ]
        .into_iter()
        .find_map(|(e, r)| rest.strip_prefix(e).map(|t| (r, t)));
        let (r, t) = hit.unwrap_or(("&", &rest[1..]));
        out.push_str(r);
        rest = t;
    }
    out.push_str(rest);
    Cow::Owned(out)
}

pub(crate) fn strip_html_fragment(raw: &str) -> String {
    if !raw.as_bytes().contains(&b'<') {
        return decode_html_entities(raw).into_owned();
    }
    let (mut out, mut tag) = (String::with_capacity(raw.len()), false);
    for ch in raw.chars() {
        match ch {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => out.push(ch),
            _ => {}
        }
    }
    decode_html_entities(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_trims_candidates() {
        for (i, o) in [
            (
                "看看这个 https://weibo.com/detail/5380924097167769，不错",
                "https://weibo.com/detail/5380924097167769",
            ),
            (
                "分享 weibo.com/2247657845/RxXcJu4Fb 给你",
                "https://weibo.com/2247657845/RxXcJu4Fb",
            ),
            (
                "https://m.weibo.cn/status/RxXcJu4Fb)。",
                "https://m.weibo.cn/status/RxXcJu4Fb",
            ),
        ] {
            assert_eq!(extract_url_candidates(i), [o]);
        }
    }
}
