use std::sync::OnceLock;

use regex::Regex;

/// Extract URL candidates from arbitrary share text.
///
/// Handles full `http(s)://` URLs and bare domains such as
/// `weibo.com/detail/...` or `m.weibo.cn/status/...`.
pub fn extract_url_candidates(input: &str) -> Vec<String> {
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    let re = URL_RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:https?://[^\s<>"'`\x{3000}-\x{303F}\x{FF00}-\x{FFEF}]+|(?:[a-z0-9-]+\.)+[a-z]{2,}(?:/[^\s<>"'`\x{3000}-\x{303F}\x{FF00}-\x{FFEF}]*)?)"#,
        )
        .expect("constant URL regex must compile")
    });

    let mut candidates = Vec::new();
    for matched in re.find_iter(input) {
        let mut candidate = matched.as_str().trim().to_owned();
        trim_trailing_punctuation(&mut candidate);
        if candidate.is_empty() {
            continue;
        }
        if !starts_with_http(&candidate) {
            candidate = format!("https://{candidate}");
        }
        candidates.push(candidate);
    }
    candidates
}

fn starts_with_http(value: &str) -> bool {
    value
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || value
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
}

fn trim_trailing_punctuation(value: &mut String) {
    const TRAILING: &[char] = &[
        '.', ',', ';', ':', '!', '?', ')', ']', '}', '>', '，', '。', '；', '：', '！', '？', '）',
        '】', '》', '」', '』', '”', '’',
    ];
    while value
        .chars()
        .next_back()
        .is_some_and(|ch| TRAILING.contains(&ch))
    {
        value.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_url_from_share_text() {
        let candidates =
            extract_url_candidates("看看这个 https://weibo.com/detail/5380924097167769，不错");
        assert_eq!(candidates, ["https://weibo.com/detail/5380924097167769"]);
    }

    #[test]
    fn extracts_schemeless_url() {
        let candidates = extract_url_candidates("分享 weibo.com/2247657845/RxXcJu4Fb 给你");
        assert_eq!(candidates, ["https://weibo.com/2247657845/RxXcJu4Fb"]);
    }

    #[test]
    fn trims_trailing_punctuation() {
        let candidates = extract_url_candidates("https://m.weibo.cn/status/RxXcJu4Fb)。");
        assert_eq!(candidates, ["https://m.weibo.cn/status/RxXcJu4Fb"]);
    }
}
