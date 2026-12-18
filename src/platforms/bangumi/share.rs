//! Extract and normalize Bangumi topic and blog URLs.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BangumiKind {
    SubjectTopic,
    GroupTopic,
    Blog,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BangumiTarget {
    pub kind: BangumiKind,
    pub id: String,
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:www\.)?(?:bgm\.tv|bangumi\.tv|chii\.in)/(?:subject/topic|group/topic|rakuen/topic/(?:subject|group)|blog)/\d+[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant Bangumi regex must compile")
    });

    for matched in regex.find_iter(input) {
        let candidate = trim_url_candidate(matched.as_str());
        let Ok(mut url) = Url::parse(candidate) else {
            continue;
        };
        if url.scheme() == "http" {
            let _ = url.set_scheme("https");
        }
        if let Ok(target) = parse_target(&url) {
            return canonical_url(&target);
        }
    }
    Err(Error::UnsupportedUrl)
}

pub(super) fn canonical_url(target: &BangumiTarget) -> Result<Url> {
    let path = match target.kind {
        BangumiKind::SubjectTopic => format!("subject/topic/{}", target.id),
        BangumiKind::GroupTopic => format!("group/topic/{}", target.id),
        BangumiKind::Blog => format!("blog/{}", target.id),
    };
    Url::parse(&format!("https://bgm.tv/{path}")).map_err(|_| Error::UnsupportedUrl)
}

pub(super) fn parse_target(url: &Url) -> Result<BangumiTarget> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return Err(Error::UnsupportedUrl);
    }
    let host = url
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or(Error::UnsupportedUrl)?;
    if !matches!(
        host.as_str(),
        "bgm.tv" | "www.bgm.tv" | "bangumi.tv" | "www.bangumi.tv" | "chii.in" | "www.chii.in"
    ) {
        return Err(Error::UnsupportedUrl);
    }
    let segments: Vec<&str> = url
        .path()
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let (kind, id) = match segments.as_slice() {
        ["subject", "topic", id, ..] => (BangumiKind::SubjectTopic, *id),
        ["group", "topic", id, ..] => (BangumiKind::GroupTopic, *id),
        ["rakuen", "topic", "subject", id, ..] => (BangumiKind::SubjectTopic, *id),
        ["rakuen", "topic", "group", id, ..] => (BangumiKind::GroupTopic, *id),
        ["blog", id, ..] => (BangumiKind::Blog, *id),
        _ => return Err(Error::UnsupportedUrl),
    };
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::UnsupportedUrl);
    }
    Ok(BangumiTarget {
        kind,
        id: id.to_owned(),
    })
}
