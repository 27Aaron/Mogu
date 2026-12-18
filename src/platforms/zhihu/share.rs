//! Extract and normalize Zhihu QA, Zhuanlan, Pin, and Daily URLs.

use regex::Regex;
use url::Url;

use crate::{Error, Result, url::trim_url_candidate};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ZhihuTarget {
    Question {
        question_id: String,
        answer_id: Option<String>,
    },
    Answer(String),
    Zhuanlan(String),
    Pin(String),
    Daily(String),
}

pub fn extract_share_url(input: &str) -> Result<Url> {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)https?://(?:www|zhuanlan|daily)\.zhihu\.com/(?:pin|question|answer|p|story|appview/p)/[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]*"#,
        )
        .expect("constant Zhihu regex must compile")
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

pub(super) fn canonical_url(target: &ZhihuTarget) -> Result<Url> {
    let raw = match target {
        ZhihuTarget::Question {
            question_id,
            answer_id: Some(aid),
        } => format!("https://www.zhihu.com/question/{question_id}/answer/{aid}"),
        ZhihuTarget::Question {
            question_id,
            answer_id: None,
        } => format!("https://www.zhihu.com/question/{question_id}"),
        ZhihuTarget::Answer(aid) => format!("https://www.zhihu.com/answer/{aid}"),
        ZhihuTarget::Zhuanlan(id) => format!("https://zhuanlan.zhihu.com/p/{id}"),
        ZhihuTarget::Pin(id) => format!("https://www.zhihu.com/pin/{id}"),
        ZhihuTarget::Daily(id) => format!("https://daily.zhihu.com/story/{id}"),
    };
    Url::parse(&raw).map_err(|_| Error::UnsupportedUrl)
}

pub(super) fn parse_target(url: &Url) -> Result<ZhihuTarget> {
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
        "www.zhihu.com" | "zhuanlan.zhihu.com" | "daily.zhihu.com"
    ) {
        return Err(Error::UnsupportedUrl);
    }

    let segments: Vec<&str> = url
        .path()
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    match segments.as_slice() {
        ["question", qid, "answer", aid, ..] if is_digits(qid) && is_digits(aid) => {
            Ok(ZhihuTarget::Question {
                question_id: (*qid).to_owned(),
                answer_id: Some((*aid).to_owned()),
            })
        }
        ["question", qid, ..] if is_digits(qid) => Ok(ZhihuTarget::Question {
            question_id: (*qid).to_owned(),
            answer_id: None,
        }),
        ["answer", aid, ..] if is_digits(aid) => Ok(ZhihuTarget::Answer((*aid).to_owned())),
        ["p", id, ..] | ["appview", "p", id, ..] if is_digits(id) => {
            Ok(ZhihuTarget::Zhuanlan((*id).to_owned()))
        }
        ["pin", id, ..] if is_digits(id) => Ok(ZhihuTarget::Pin((*id).to_owned())),
        ["story", id, ..] if is_digits(id) => Ok(ZhihuTarget::Daily((*id).to_owned())),
        _ => Err(Error::UnsupportedUrl),
    }
}

fn is_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}
