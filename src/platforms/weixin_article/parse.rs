//! Map Weixin Official Account article HTML into normalized posts.

use std::sync::{Arc, LazyLock, Mutex};

use htmd::{
    HtmlToMarkdown,
    element_handler::{Element, HandlerResult, Handlers},
};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value};
use url::Url;

use crate::{
    Error, PlatformId, Result,
    media::host::is_reviewed_https_url,
    model::{MediaSource, MediaSourceKind, ResolvedPost, VideoCodec},
    platforms::util::{
        MAX_HTML_DEPTH, MAX_HTML_NODES, ensure_html_bounded, normalize_markdown,
        normalize_whitespace,
    },
};

use super::hosts::REVIEWED_MEDIA_HOSTS;

static TITLE_SELECTOR: LazyLock<Selector> = LazyLock::new(|| {
    Selector::parse("#activity-name").expect("constant title selector must compile")
});
static META_SELECTOR: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("meta").expect("constant meta selector must compile"));
static SCRIPT_SELECTOR: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("script").expect("constant script selector must compile"));
static CONTENT_SELECTORS: [LazyLock<Selector>; 2] = [
    LazyLock::new(|| {
        Selector::parse("#js_content").expect("constant content selector must compile")
    }),
    LazyLock::new(|| {
        Selector::parse(".rich_media_content").expect("constant content selector must compile")
    }),
];
static HTML_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"</?[a-zA-Z][^>]*>").expect("constant tag regex"));
static HTML_BR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>").expect("constant br regex"));

const CGI_DATA_MARKER: &str = "cgiDataNew";
const MAX_JS_PARSE_DEPTH: usize = 64;
const MAX_JS_PARSE_BYTES: usize = 1024 * 1024;

// Upstream Weixin renders these notices in Simplified Chinese. The literals
// below are matched verbatim against live pages, so they must not be
// translated; a mismatch would silently disable the check.
const RATE_LIMIT_MARKERS: &[&str] = &[
    "访问过于频繁",
    "操作过于频繁",
    "操作频繁",
    "当前环境异常",
    "环境异常",
];

/// Verbatim upstream notices; see [`RATE_LIMIT_MARKERS`].
const UNAVAILABLE_MARKERS: &[&str] = &[
    "该内容已被发布者删除",
    "此内容因违规无法查看",
    "内容已被删除",
    "该公众号已迁移",
    "此内容被多人投诉",
    "链接已过期",
    "该内容暂时无法查看",
    "请在微信客户端打开链接",
];

pub(super) fn build_post(html: &str, canonical_url: Url, post_id: String) -> Result<ResolvedPost> {
    let document = Html::parse_document(html);

    if let Some(cgi_data) = extract_cgi_data(&document)
        && let Some(post) = build_from_cgi_data(&cgi_data, &canonical_url, &post_id)?
    {
        return Ok(post);
    }

    // A missing content container means the page is not a normal article. Check
    // explicit upstream messages before reporting a structural change.
    let Some(container) = find_content_container(&document) else {
        check_page_state(html)?;
        return Err(Error::UpstreamChanged);
    };

    ensure_html_bounded(*container, MAX_HTML_DEPTH, MAX_HTML_NODES)?;
    let title = article_title(&document);
    let cover_url = article_cover(&document);
    let (content, image_urls) = article_body(container);

    let mut images = image_urls.into_iter().map(image_source).collect::<Vec<_>>();

    if images.is_empty() {
        // Some articles (for example, cover-only notices) have no body images.
        if let Some(cover) = cover_url.clone() {
            images.push(image_source(cover));
        }
    }
    if images.is_empty() {
        // Some pages keep an empty content container next to an explicit
        // upstream notice; the notice is the more accurate answer.
        check_page_state(html)?;
        if content.is_some() {
            return ResolvedPost::new_rich_text(
                PlatformId::WeixinArticle,
                post_id,
                canonical_url,
                title,
                cover_url,
                content,
                Vec::new(),
            );
        }
        return Err(Error::MediaUnavailable);
    }

    let post = ResolvedPost::new_image_set(
        PlatformId::WeixinArticle,
        post_id,
        canonical_url,
        title,
        cover_url,
        images,
    )?;
    Ok(post.with_content(content))
}

fn build_from_cgi_data(
    data: &Value,
    canonical_url: &Url,
    post_id: &str,
) -> Result<Option<ResolvedPost>> {
    let show_type = data.get("item_show_type").and_then(value_as_i64);
    match show_type {
        // `item_show_type`: 8 = image note, 10 = pure text, 0 = standard article.
        Some(8) => {
            let title = data
                .get("title")
                .and_then(Value::as_str)
                .and_then(normalize_whitespace);
            let text = data
                .get("content_noencode")
                .and_then(Value::as_str)
                .and_then(clean_inline_html_text);
            let mut photos = Vec::new();
            if let Some(entries) = data.get("picture_page_info_list").and_then(Value::as_array) {
                for entry in entries {
                    let raw = entry
                        .pointer("/watermark_info/cdn_url")
                        .and_then(Value::as_str)
                        .or_else(|| entry.get("cdn_url").and_then(Value::as_str));
                    if let Some(url) = raw.and_then(reviewed_media_url)
                        && !photos.iter().any(|existing: &Url| existing == &url)
                    {
                        photos.push(url);
                    }
                }
            }
            if photos.is_empty() {
                return Ok(Some(ResolvedPost::new_text(
                    PlatformId::WeixinArticle,
                    post_id,
                    canonical_url.clone(),
                    title,
                    text,
                )?));
            }
            let cover_url = photos.first().cloned();
            let sources = photos.into_iter().map(image_source).collect::<Vec<_>>();
            let post = ResolvedPost::new_image_set(
                PlatformId::WeixinArticle,
                post_id,
                canonical_url.clone(),
                title,
                cover_url,
                sources,
            )?;
            Ok(Some(post.with_content(text)))
        }
        Some(10) => {
            let text = data
                .pointer("/text_page_info/content_noencode")
                .and_then(Value::as_str)
                .or_else(|| data.get("content_noencode").and_then(Value::as_str))
                .and_then(clean_inline_html_text);
            let title = data
                .get("title")
                .and_then(Value::as_str)
                .and_then(normalize_whitespace);
            Ok(Some(ResolvedPost::new_text(
                PlatformId::WeixinArticle,
                post_id,
                canonical_url.clone(),
                title,
                text,
            )?))
        }
        _ => Ok(None),
    }
}

fn value_as_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn clean_inline_html_text(raw: &str) -> Option<String> {
    let decoded = decode_basic_html_entities(raw);
    let with_newlines = HTML_BR_RE.replace_all(&decoded, "\n");
    let stripped = HTML_TAG_RE.replace_all(&with_newlines, "");
    let decoded_again = decode_basic_html_entities(&stripped);
    let trimmed = decoded_again.trim().to_owned();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn decode_basic_html_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn extract_cgi_data(document: &Html) -> Option<Value> {
    for script in document.select(&SCRIPT_SELECTOR) {
        let text = script.text().collect::<String>();
        let Some(pos) = text.find(CGI_DATA_MARKER) else {
            continue;
        };
        let rest = &text[pos + CGI_DATA_MARKER.len()..];
        let Some(brace_idx) = rest.find('{') else {
            continue;
        };
        let slice = &rest[brace_idx..];
        if slice.len() > MAX_JS_PARSE_BYTES {
            continue;
        }
        let mut parser = JsObjectParser::new(slice);
        if let Some(value) = parser.parse_value(0) {
            return Some(value);
        }
    }
    None
}

// Bounded parser for Weixin's non-JSON `window.cgiDataNew` object literal.
struct JsObjectParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsObjectParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws_and_comments(&mut self) {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else if b == b'/' && self.bytes.get(self.pos + 1) == Some(&b'/') {
                self.pos += 2;
                while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
            } else if b == b'/' && self.bytes.get(self.pos + 1) == Some(&b'*') {
                self.pos += 2;
                while self.pos + 1 < self.bytes.len()
                    && !(self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/')
                {
                    self.pos += 1;
                }
                self.pos = (self.pos + 2).min(self.bytes.len());
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_JS_PARSE_DEPTH {
            return None;
        }
        self.skip_ws_and_comments();
        let value = match self.peek()? {
            b'{' => self.parse_object(depth + 1)?,
            b'[' => self.parse_array(depth + 1)?,
            b'\'' | b'"' => Value::String(self.parse_string()?),
            b'-' | b'0'..=b'9' => self.parse_number()?,
            _ => self.parse_keyword()?,
        };
        // Weixin encodes numeric flags as `'8' * 1` JS coercions.
        let saved = self.pos;
        self.skip_ws_and_comments();
        if self.peek() == Some(b'*') {
            self.pos += 1;
            self.skip_ws_and_comments();
            if self.peek() == Some(b'1')
                && !self
                    .bytes
                    .get(self.pos + 1)
                    .is_some_and(|b| b.is_ascii_digit() || *b == b'.')
            {
                self.pos += 1;
                if let Some(n) = value_as_i64(&value) {
                    return Some(Value::Number(n.into()));
                }
                return Some(value);
            }
            self.pos = saved;
        }
        Some(value)
    }

    fn parse_object(&mut self, depth: usize) -> Option<Value> {
        self.pos += 1; // '{'
        let mut map = Map::new();
        loop {
            self.skip_ws_and_comments();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Some(Value::Object(map));
            }
            let key = match self.peek()? {
                b'\'' | b'"' => self.parse_string()?,
                _ => self.parse_ident()?,
            };
            self.skip_ws_and_comments();
            if self.peek() != Some(b':') {
                return None;
            }
            self.pos += 1;
            let val = self.parse_value(depth)?;
            map.insert(key, val);
            self.skip_ws_and_comments();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Some(Value::Object(map));
                }
                _ => return None,
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Option<Value> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        loop {
            self.skip_ws_and_comments();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Some(Value::Array(items));
            }
            items.push(self.parse_value(depth)?);
            self.skip_ws_and_comments();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Some(Value::Array(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_ident(&mut self) -> Option<String> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$') {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return None;
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()
            .map(str::to_owned)
    }

    fn parse_string(&mut self) -> Option<String> {
        let quote = self.peek()?;
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == quote {
                self.pos += 1;
                return Some(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self.bytes.get(self.pos)?;
                if !esc.is_ascii() {
                    let ch = self.src.get(self.pos..)?.chars().next()?;
                    self.pos += ch.len_utf8();
                    out.push(ch);
                    continue;
                }
                self.pos += 1;
                match esc {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'\\' => out.push('\\'),
                    b'\'' => out.push('\''),
                    b'"' => out.push('"'),
                    b'/' => out.push('/'),
                    b'x' => {
                        let hex = self.src.get(self.pos..self.pos + 2)?;
                        let code = u8::from_str_radix(hex, 16).ok()?;
                        self.pos += 2;
                        out.push(char::from(code));
                    }
                    b'u' => {
                        let hex = self.src.get(self.pos..self.pos + 4)?;
                        let code = u32::from_str_radix(hex, 16).ok()?;
                        self.pos += 4;
                        if (0xD800..=0xDBFF).contains(&code)
                            && self.bytes.get(self.pos..self.pos + 2) == Some(b"\\u")
                            && let Some(low_hex) = self.src.get(self.pos + 2..self.pos + 6)
                            && let Ok(low) = u32::from_str_radix(low_hex, 16)
                            && (0xDC00..=0xDFFF).contains(&low)
                        {
                            self.pos += 6;
                            let combined = 0x10000 + (((code - 0xD800) << 10) | (low - 0xDC00));
                            if let Some(ch) = char::from_u32(combined) {
                                out.push(ch);
                            }
                        } else if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                    other => out.push(char::from(other)),
                }
                continue;
            }
            // Copy contiguous unescaped bytes in O(1) amortized time (`quote` and `\` are ASCII).
            let start = self.pos;
            while self.pos < self.bytes.len() {
                let next = self.bytes[self.pos];
                if next == quote || next == b'\\' {
                    break;
                }
                self.pos += 1;
            }
            out.push_str(self.src.get(start..self.pos)?);
        }
        None
    }

    fn parse_number(&mut self) -> Option<Value> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-') {
                self.pos += 1;
            } else {
                break;
            }
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        if let Ok(i) = raw.parse::<i64>() {
            return Some(Value::Number(i.into()));
        }
        let f = raw.parse::<f64>().ok()?;
        serde_json::Number::from_f64(f).map(Value::Number)
    }

    fn parse_keyword(&mut self) -> Option<Value> {
        let word = self.parse_ident()?;
        match word.as_str() {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            "null" | "undefined" => Some(Value::Null),
            _ => None,
        }
    }
}

/// Rejects pages that render an explicit unavailable or rate-limit message.
pub(super) fn check_page_state(html: &str) -> Result<()> {
    if RATE_LIMIT_MARKERS
        .iter()
        .any(|marker| html.contains(marker))
    {
        return Err(Error::RateLimited);
    }
    if UNAVAILABLE_MARKERS
        .iter()
        .any(|marker| html.contains(marker))
    {
        return Err(Error::NotFound);
    }
    Ok(())
}

fn article_title(document: &Html) -> Option<String> {
    if let Some(title) = document.select(&TITLE_SELECTOR).next().and_then(|element| {
        let text = element.text().collect::<String>();
        normalize_whitespace(&text)
    }) {
        return Some(title);
    }
    meta_content(document, &["og:title", "twitter:title"])
}

fn article_cover(document: &Html) -> Option<Url> {
    meta_content(document, &["og:image", "twitter:image"]).and_then(|raw| reviewed_media_url(&raw))
}

fn meta_content(document: &Html, keys: &[&str]) -> Option<String> {
    for element in document.select(&META_SELECTOR) {
        let value = element.value();
        let name = value
            .attr("property")
            .or_else(|| value.attr("name"))
            .or_else(|| value.attr("itemprop"));
        let Some(name) = name else { continue };
        if !keys.iter().any(|key| name.eq_ignore_ascii_case(key)) {
            continue;
        }
        if let Some(content) = value.attr("content").and_then(normalize_whitespace) {
            return Some(content);
        }
    }
    None
}

fn find_content_container(document: &Html) -> Option<ElementRef<'_>> {
    CONTENT_SELECTORS
        .iter()
        .find_map(|selector| document.select(selector).next())
}

/// Converts the article body to Markdown and collects reviewed images in the
/// same document order. Each image is emitted inline as a Markdown image so the
/// downloader can rewrite it to the saved local filename later.
fn article_body(container: ElementRef<'_>) -> (Option<String>, Vec<Url>) {
    let images = Arc::new(Mutex::new(Vec::<Url>::new()));
    let handler_images = Arc::clone(&images);
    let converter = HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style"])
        .add_handler(
            vec!["img"],
            move |_handlers: &dyn Handlers, element: &Element<'_>| -> Option<HandlerResult> {
                let url = element
                    .node
                    .attr("data-src")
                    .as_deref()
                    .and_then(reviewed_media_url)
                    .or_else(|| {
                        element
                            .node
                            .attr("src")
                            .as_deref()
                            .and_then(reviewed_media_url)
                    })?;
                let mut images = handler_images.lock().ok()?;
                if !images.iter().any(|existing| existing == &url) {
                    images.push(url.clone());
                }
                Some(format!("![{}]({url})", crate::i18n::t("markdown.image_alt")).into())
            },
        )
        .build();

    let markdown = converter.convert(container.inner_html());
    let image_urls = images
        .lock()
        .map(|images| images.clone())
        .unwrap_or_default();
    let content = markdown
        .ok()
        .map(|markdown| normalize_markdown(&markdown))
        .filter(|content| !content.is_empty());
    (content, image_urls)
}

/// Normalizes a protocol-relative or plain-HTTP media URL and checks it against
/// the reviewed allowlist. Only the host is logged; signed URLs stay private.
fn reviewed_media_url(raw: &str) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 4096 {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("data:") || lower.starts_with("javascript:") {
        return None;
    }

    let candidate = if let Some(rest) = raw.strip_prefix("//") {
        format!("https://{rest}")
    } else if lower.starts_with("http://") {
        format!("https://{}", &raw["http://".len()..])
    } else {
        raw.to_owned()
    };

    let mut url = Url::parse(&candidate).ok()?;
    url.set_fragment(None);
    if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
        return None;
    }
    if !is_reviewed_https_url(&url, REVIEWED_MEDIA_HOSTS) {
        if let Some(host) = url.host_str() {
            tracing::debug!(host, "skipping unreviewed Weixin article media host");
        }
        return None;
    }
    Some(url)
}

fn image_source(url: Url) -> MediaSource {
    MediaSource {
        url,
        codec: VideoCodec::Unknown,
        provenance: MediaSourceKind::Direct,
        width: None,
        height: None,
        size_hint: None,
        decode_key: None,
        label: None,
        bitrate_bps: None,
        duration_secs: None,
        thumb_url: None,
    }
}

#[cfg(test)]
mod tests {
    use super::JsObjectParser;

    #[test]
    fn js_object_parser_decodes_surrogate_pairs_and_large_strings_in_linear_time() {
        let large = "文字".repeat(100_000);
        let src = format!(r#"{{title: "hello \uD83D\uDE00", body: "{large}"}}"#);
        let mut parser = JsObjectParser::new(&src);
        let parsed = parser.parse_object(0).expect("valid js object");
        assert_eq!(parsed["title"].as_str(), Some("hello 😀"));
        assert_eq!(parsed["body"].as_str(), Some(large.as_str()));
    }
}
