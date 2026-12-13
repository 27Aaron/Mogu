//! Extract URLs from free-form share text.

/// Chat punctuation commonly attached to shared URLs.
pub const URL_TRAILING_PUNCT: &[char] = &[
    '。', '，', ',', '.', '！', '!', '？', '?', ')', '）', ']', '】', '、',
];

/// Trims everything after the URL itself.
///
/// Share regexes stop at whitespace and quotes, so text glued directly to a
/// link would otherwise be swallowed into it: `…/sph/AzJ7CGPYWD，超好笑`
/// becomes a path that does not exist, and `…&sn=deadbeef，快看` silently
/// corrupts the post id. Every supported share link is pure ASCII, so the
/// candidate is cut at the first non-ASCII character, then common closing
/// punctuation is trimmed.
pub fn trim_url_candidate(matched: &str) -> &str {
    let url_end = matched
        .find(|ch: char| !ch.is_ascii())
        .unwrap_or(matched.len());
    matched[..url_end].trim_end_matches(URL_TRAILING_PUNCT)
}

/// Returns the first HTTPS URL, matching the scheme case-insensitively.
pub fn first_https_url(input: &str) -> Option<&str> {
    const HTTPS_PREFIX: &[u8] = b"https://";
    let lowercase_start = input.find("https://");
    let prefix_end = lowercase_start.unwrap_or(input.len());
    let start = input
        .as_bytes()
        .get(..prefix_end)
        .and_then(|prefix| {
            prefix
                .windows(HTTPS_PREFIX.len())
                .position(|window| window.eq_ignore_ascii_case(HTTPS_PREFIX))
        })
        .or(lowercase_start)?;
    let rest = &input[start..];
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let candidate = trim_url_candidate(&rest[..end]);
    (!candidate.is_empty()).then_some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_common_chat_punctuation() {
        assert_eq!(
            trim_url_candidate("https://v.douyin.com/q75E3VmAe6A/。"),
            "https://v.douyin.com/q75E3VmAe6A/"
        );
        assert_eq!(
            trim_url_candidate("https://weixin.qq.com/sph/AzJ7CGPYWD】"),
            "https://weixin.qq.com/sph/AzJ7CGPYWD"
        );
        assert_eq!(
            trim_url_candidate("https://cdn.example.com/path.with.dots/file.mp4"),
            "https://cdn.example.com/path.with.dots/file.mp4"
        );
    }

    #[test]
    fn cuts_text_and_punctuation_glued_to_the_link() {
        // CJK closing marks and text directly after a share link.
        assert_eq!(
            trim_url_candidate("https://weixin.qq.com/sph/AzJ7CGPYWD，超好笑"),
            "https://weixin.qq.com/sph/AzJ7CGPYWD"
        );
        assert_eq!(
            trim_url_candidate("https://mp.weixin.qq.com/s/AbCdEf123456」"),
            "https://mp.weixin.qq.com/s/AbCdEf123456"
        );
        assert_eq!(
            trim_url_candidate("https://v.douyin.com/q75E3VmAe6A/【標題】"),
            "https://v.douyin.com/q75E3VmAe6A/"
        );
        assert_eq!(
            trim_url_candidate("https://weibo.com/1234567890》"),
            "https://weibo.com/1234567890"
        );
        // A glued query value must not leak into the post id.
        assert_eq!(
            trim_url_candidate("https://mp.weixin.qq.com/s?__biz=MzA5&mid=1&sn=deadbeef，快看"),
            "https://mp.weixin.qq.com/s?__biz=MzA5&mid=1&sn=deadbeef"
        );
        // Percent-encoding is ASCII and survives untouched.
        assert_eq!(
            trim_url_candidate("https://www.bilibili.com/video/BV1GJ411x7h7?p=2%2F3"),
            "https://www.bilibili.com/video/BV1GJ411x7h7?p=2%2F3"
        );
    }

    #[test]
    fn finds_first_https_url_in_share_text() {
        assert_eq!(
            first_https_url("看看 https://www.bilibili.com/video/BV1GJ411x7h7 這個"),
            Some("https://www.bilibili.com/video/BV1GJ411x7h7")
        );
        assert_eq!(first_https_url("no link here"), None);
    }

    #[test]
    fn finds_scheme_case_insensitively() {
        assert_eq!(
            first_https_url("first HTTPS://example.com/upper second https://example.com/lower"),
            Some("HTTPS://example.com/upper")
        );
    }
}
