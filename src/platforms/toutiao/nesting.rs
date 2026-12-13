//! Pre-parse nesting guard for Toutiao article markup.
//!
//! The HTML parser does not recurse, but several of its per-token steps walk
//! the stack of open elements, so parse time grows with the nesting depth
//! squared. That cost is paid before the tree exists, and the depth cap in
//! `parse.rs` can only inspect the tree afterwards, so the depth is bounded
//! from the raw markup up front.
//!
//! The scan deliberately models less than a real tokenizer. It only has to
//! stay an *upper* bound on the real nesting: every non-void start tag opens
//! one element, and an end tag closes elements only down to a matching name
//! with no barrier in between. Over-estimating merely rejects markup sooner.
//!
//! This is a best-effort filter, not a proof. It models HTML content: inside
//! foreign content (`<svg>`/`<math>`) the parser keeps reading markup where it
//! would switch to raw text in HTML, so nesting hidden there can be deeper than
//! the bound reports. The depth cap applied to the parsed tree is what
//! guarantees the process never aborts; this scan only spares the ordinary
//! cases the quadratic parse.

use std::collections::HashSet;

/// Elements that never wrap children, so they add no nesting.
const VOID_ELEMENTS: &[&[u8]] = &[
    b"area", b"base", b"br", b"col", b"embed", b"hr", b"img", b"input", b"link", b"meta", b"param",
    b"source", b"track", b"wbr",
];

/// Elements whose content is text rather than markup. `plaintext` is included
/// because it never closes, which the scan treats as text to the end.
const RAW_TEXT_ELEMENTS: &[&[u8]] = &[
    b"iframe",
    b"noembed",
    b"noframes",
    b"plaintext",
    b"script",
    b"style",
    b"textarea",
    b"title",
    b"xmp",
];

/// Behind one of these the parser ignores an end tag aimed at anything opened
/// earlier, so a matching name further down closes nothing.
const END_TAG_BARRIERS: &[&[u8]] = &[
    b"applet",
    b"caption",
    b"frameset",
    b"head",
    b"html",
    b"marquee",
    b"object",
    b"select",
    b"table",
    b"td",
    b"template",
    b"th",
];

/// Table parts are matched against this shorter barrier list, mirroring the
/// parser's "table scope", so a stray `</table>` still closes its own cells.
const TABLE_SCOPE_BARRIERS: &[&[u8]] = &[b"html", b"table", b"template"];

/// End tags that use [`TABLE_SCOPE_BARRIERS`].
const TABLE_PARTS: &[&[u8]] = &[
    b"caption",
    b"col",
    b"colgroup",
    b"table",
    b"tbody",
    b"td",
    b"tfoot",
    b"th",
    b"thead",
    b"tr",
];

/// Formatting elements survive on the parser's active list when an ancestor's
/// end tag pops them, and are re-created as nested elements afterwards. They
/// therefore still count towards the real depth after they are popped.
const FORMATTING_ELEMENTS: &[&[u8]] = &[
    b"a", b"b", b"big", b"code", b"em", b"font", b"i", b"nobr", b"s", b"small", b"strike",
    b"strong", b"tt", b"u",
];

/// Opening one of these inserts a marker, beyond which no older formatting
/// entry is ever re-created.
const MARKER_ELEMENTS: &[&[u8]] = &[b"applet", b"marquee", b"object", b"td", b"th"];

/// Extra comparisons the scan may spend beyond one per input byte.
const WORK_SLACK: usize = 1024;

/// Result of one left-to-right pass over raw markup.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct NestingScan {
    /// Upper bound on how deeply the parser will nest elements.
    pub(super) max_depth: usize,
    /// Set when the scan outran its linear work budget. Only crafted markup
    /// does that, so callers reject it together with deep nesting.
    pub(super) work_exceeded: bool,
}

/// True when the markup nests deeper than `limit` or is crafted so that even
/// this scan cannot stay linear.
pub(super) fn exceeds(html: &str, limit: usize) -> bool {
    let scan = scan(html);
    scan.work_exceeded || scan.max_depth > limit
}

pub(super) fn scan(html: &str) -> NestingScan {
    let bytes = html.as_bytes();
    let mut scan = Scan {
        open: Vec::new(),
        absent: HashSet::new(),
        dangling_formatting: 0,
        max_depth: 0,
        work: 0,
        // Well-formed markup costs about one comparison per start tag, which
        // is far below one per byte.
        work_budget: bytes.len() + WORK_SLACK,
        work_exceeded: false,
    };
    let mut index = 0;
    while !scan.work_exceeded {
        let Some(start) = find_byte(bytes, index, b'<') else {
            break;
        };
        let rest = &bytes[start + 1..];
        index = match (rest.first(), rest.get(1)) {
            (Some(b'-'), _) if bytes[start..].starts_with(b"<!--") => comment_end(bytes, start + 4),
            (Some(b'!'), _) | (Some(b'?'), _) => {
                find_byte(rest, 0, b'>').map_or(bytes.len(), |end| start + 1 + end + 1)
            }
            (Some(b'/'), Some(byte)) if byte.is_ascii_alphabetic() => {
                let (name, end) = read_tag(rest, 1);
                scan.close(name);
                start + 1 + end
            }
            (Some(byte), _) if byte.is_ascii_alphabetic() => {
                let (name, end) = read_tag(rest, 0);
                scan.start_tag(bytes, name, start + 1 + end)
            }
            _ => start + 1,
        };
    }
    NestingScan {
        max_depth: scan.max_depth,
        work_exceeded: scan.work_exceeded,
    }
}

struct Scan<'a> {
    open: Vec<&'a [u8]>,
    /// Names confirmed not to be open anywhere, so a repeated stray end tag
    /// does not walk the stack again.
    absent: HashSet<&'a [u8]>,
    /// Formatting elements an ancestor's end tag has popped since the last
    /// marker; the parser can re-create every one of them.
    dangling_formatting: usize,
    max_depth: usize,
    work: usize,
    work_budget: usize,
    work_exceeded: bool,
}

impl<'a> Scan<'a> {
    /// Records a start tag and returns where to resume scanning.
    fn start_tag(&mut self, bytes: &[u8], name: &'a [u8], after_tag: usize) -> usize {
        if is_any(name, RAW_TEXT_ELEMENTS) {
            return raw_text_end(bytes, after_tag, name);
        }
        if is_any(name, VOID_ELEMENTS) {
            // `<col>` without an explicit column group gets one inserted.
            if eq(name, b"col") && self.top_is(b"table") {
                self.open_element(b"colgroup");
            }
            return after_tag;
        }
        // The parser inserts these wrappers when authors omit them.
        if is_any(name, &[b"td", b"th"]) {
            if self.top_is(b"table") {
                self.open_element(b"tbody");
            }
            if self.top_is_any(&[b"tbody", b"thead", b"tfoot"]) {
                self.open_element(b"tr");
            }
        } else if eq(name, b"tr") && self.top_is(b"table") {
            self.open_element(b"tbody");
        }
        self.open_element(name);
        after_tag
    }

    fn open_element(&mut self, name: &'a [u8]) {
        if is_any(name, MARKER_ELEMENTS) {
            self.dangling_formatting = 0;
        }
        self.absent.remove(name);
        self.open.push(name);
        self.max_depth = self
            .max_depth
            .max(self.open.len() + self.dangling_formatting);
    }

    /// Applies an end tag: the matching element and everything above it is
    /// popped, unless a barrier sits in between, in which case nothing closes.
    fn close(&mut self, name: &'a [u8]) {
        if self.absent.contains(name) {
            return;
        }
        let barriers = if is_any(name, TABLE_PARTS) {
            TABLE_SCOPE_BARRIERS
        } else {
            END_TAG_BARRIERS
        };
        let mut blocked = false;
        let mut matched = None;
        let mut steps = 0usize;
        for distance in 0..self.open.len() {
            let open = self.open[self.open.len() - 1 - distance];
            steps += 1;
            if self.work + steps > self.work_budget {
                self.work_exceeded = true;
                return;
            }
            if eq(open, name) {
                matched = Some(distance);
                break;
            }
            if is_any(open, barriers) {
                blocked = true;
                break;
            }
        }
        self.work += steps;
        let Some(distance) = matched else {
            if !blocked {
                // Nothing of that name is open, so the parser drops the end
                // tag; for a formatting element it also drops one active entry.
                self.absent.insert(name);
                if is_any(name, FORMATTING_ELEMENTS) {
                    self.dangling_formatting = self.dangling_formatting.saturating_sub(1);
                }
            }
            return;
        };
        let popped = self.open.split_off(self.open.len() - distance - 1);
        // The matched element has its own end tag; the ones above it were
        // closed implicitly and stay re-creatable when they format text.
        for element in &popped[..popped.len() - 1] {
            if is_any(element, FORMATTING_ELEMENTS) {
                self.dangling_formatting += 1;
            }
        }
    }

    fn top_is(&self, name: &[u8]) -> bool {
        self.open
            .last()
            .is_some_and(|top| top.eq_ignore_ascii_case(name))
    }

    fn top_is_any(&self, names: &[&[u8]]) -> bool {
        self.open.last().is_some_and(|top| is_any(top, names))
    }
}

/// Returns the tag name and the offset just past the `>` that ends the tag,
/// or the end of the input for an unterminated tag.
///
/// Attribute values are followed the way the tokenizer does, just far enough to
/// find the real end of the tag. Stopping at the first `>` is not sound: a
/// quoted value may hold `>` and even markup (`title="x > </div>"`), and an end
/// tag read out of it would close an element the parser keeps open, hiding
/// real nesting from the scan.
fn read_tag(rest: &[u8], name_start: usize) -> (&[u8], usize) {
    let body = &rest[name_start..];
    let name_len = body
        .iter()
        .position(|byte| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>'))
        .unwrap_or(body.len());
    let end =
        tag_end(&body[name_len..]).map_or(rest.len(), |offset| name_start + name_len + offset + 1);
    (&body[..name_len], end)
}

/// Offset of the `>` that ends a tag, given everything after its name.
///
/// Walks the tokenizer's attribute states. Outside a quoted value a `>` always
/// ends the tag, and a quote opens a value only where a value may start, so a
/// stray quote in a name or an unquoted value cannot hide the markup behind
/// it. Returns `None` when the tag never closes.
fn tag_end(after_name: &[u8]) -> Option<usize> {
    let is_space = |byte: &u8| byte.is_ascii_whitespace();
    let mut index = 0;
    loop {
        while after_name.get(index).is_some_and(is_space) {
            index += 1;
        }
        match after_name.get(index) {
            Some(b'>') => return Some(index),
            // Only a `/` directly before `>` closes the tag.
            Some(b'/') if after_name.get(index + 1) == Some(&b'>') => return Some(index + 1),
            None => return None,
            Some(_) => {}
        }
        // Attribute name.
        let name_start = index;
        while after_name
            .get(index)
            .is_some_and(|byte| !byte.is_ascii_whitespace() && !matches!(byte, b'=' | b'/' | b'>'))
        {
            index += 1;
        }
        if index == name_start {
            // A stray `=` or `/` that opens no name: step over it.
            index += 1;
            continue;
        }
        let mut cursor = index;
        while after_name.get(cursor).is_some_and(is_space) {
            cursor += 1;
        }
        if after_name.get(cursor) != Some(&b'=') {
            continue;
        }
        cursor += 1;
        while after_name.get(cursor).is_some_and(is_space) {
            cursor += 1;
        }
        match after_name.get(cursor) {
            // Quoted value: only the matching quote ends it.
            Some(quote @ (b'"' | b'\'')) => {
                cursor += 1;
                while after_name.get(cursor).is_some_and(|byte| byte != quote) {
                    cursor += 1;
                }
                if after_name.get(cursor).is_some() {
                    cursor += 1;
                }
            }
            // Missing value, or an unquoted one that ends at whitespace or `>`.
            Some(b'>') | None => {}
            Some(_) => {
                while after_name
                    .get(cursor)
                    .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'>')
                {
                    cursor += 1;
                }
            }
        }
        index = cursor;
    }
}

/// Returns the offset just past the end tag that closes `name`, or the end of
/// the input when there is none.
fn raw_text_end(bytes: &[u8], from: usize, name: &[u8]) -> usize {
    let mut index = from;
    while let Some(start) = find_byte(bytes, index, b'<') {
        let rest = &bytes[start + 1..];
        if rest.first() == Some(&b'/') {
            let (candidate, end) = read_tag(rest, 1);
            if candidate.eq_ignore_ascii_case(name) {
                return (start + 1 + end).min(bytes.len());
            }
        }
        index = start + 1;
    }
    bytes.len()
}

/// Returns the offset just past a comment that starts right before `from`.
fn comment_end(bytes: &[u8], from: usize) -> usize {
    // `<!-->` and `<!--->` are complete, empty comments.
    if bytes[from..].first() == Some(&b'>') {
        return from + 1;
    }
    if bytes[from..].starts_with(b"->") {
        return from + 2;
    }
    let mut index = from;
    while let Some(start) = find_byte(bytes, index, b'-') {
        if bytes[start..].starts_with(b"-->") {
            return start + 3;
        }
        index = start + 1;
    }
    bytes.len()
}

fn find_byte(bytes: &[u8], from: usize, byte: u8) -> Option<usize> {
    bytes[from..]
        .iter()
        .position(|candidate| *candidate == byte)
        .map(|offset| from + offset)
}

fn eq(left: &[u8], right: &[u8]) -> bool {
    left.eq_ignore_ascii_case(right)
}

fn is_any(name: &[u8], names: &[&[u8]]) -> bool {
    names.iter().any(|candidate| eq(name, candidate))
}

#[cfg(test)]
mod tests {
    use scraper::Html;

    use super::*;

    /// Depth of the deepest node, computed iteratively so the test itself is
    /// safe on the inputs it checks.
    fn exact_depth(html: &str) -> usize {
        let document = Html::parse_fragment(html);
        let mut stack = vec![(document.tree.root(), 0usize)];
        let mut deepest = 0;
        while let Some((node, depth)) = stack.pop() {
            deepest = deepest.max(depth);
            for child in node.children() {
                stack.push((child, depth + 1));
            }
        }
        deepest
    }

    fn repeated(open: &str, close: &str, times: usize) -> String {
        let mut html = String::new();
        for _ in 0..times {
            html.push_str(open);
        }
        html.push('x');
        for _ in 0..times {
            html.push_str(close);
        }
        html
    }

    #[test]
    fn markup_inside_attribute_values_cannot_hide_nesting() {
        // A quoted value may hold `>` and even an end tag. Reading that end
        // tag as markup would close an element the parser keeps open, so the
        // scan would report a shallow tree for a deep one.
        let html = repeated("<div title=\"x > </div> y\">", "", 40);
        let bound = scan(&html);
        let exact = exact_depth(&html);
        assert!(
            bound.max_depth + 8 >= exact,
            "an end tag inside a quoted value hid real depth {exact} behind a bound of {}",
            bound.max_depth
        );
        assert!(!bound.work_exceeded);

        // A quote that opens no value (in a name, or inside an unquoted value)
        // must not swallow the markup that follows it either.
        for open in ["<div data-x=a\"b>", "<div a\"b=x>", "<div title=a b=\"c>"] {
            let html = repeated(open, "", 40);
            let bound = scan(&html);
            let exact = exact_depth(&html);
            assert!(
                bound.max_depth + 8 >= exact,
                "{open}: bound {} underestimates real depth {exact}",
                bound.max_depth
            );
        }

        // A quoted `>` is still allowed: the tag closes where it should, so a
        // normal element with such a value is neither over- nor under-counted.
        for open in [
            "<div title=\"a>b\" data='c>d'>",
            "<div title='a>b' data=\"c>d\">",
        ] {
            let html = repeated(open, "</div>", 40);
            let bound = scan(&html);
            let exact = exact_depth(&html);
            assert!(
                bound.max_depth + 8 >= exact && bound.max_depth <= exact + 8,
                "{open}: bound {} vs real depth {exact}",
                bound.max_depth
            );
        }
    }

    #[test]
    fn bound_never_underestimates_the_real_nesting() {
        // (what the sample exercises, markup repeated per level, closing tags)
        let samples = [
            ("plain nesting", "<div>", "</div>"),
            ("ignored end tags", "<div></span>", ""),
            ("inline closed by an ancestor", "<div><span>", "</div>"),
            (
                "re-created formatting",
                "<div><b class=k><i class=k>",
                "</div>x",
            ),
            ("omitted li end tags", "<li>", ""),
            ("omitted p end tags", "<p>", ""),
            ("tables", "<table><tr><td>", "</td></tr></table>"),
            ("sloppy tables", "<table><tr><td>a", "</table>"),
            ("sloppy cells", "<tbody><td>a", "</td>"),
            ("stray cells", "<td>", ""),
            ("selects", "<select><option>", ""),
            ("blockquote", "<blockquote>", "</blockquote>"),
            ("list nesting", "<ul><li>", "</li></ul>"),
            ("quoted gt", "<div title=\"a>b\">", "</div>"),
            (
                "script text",
                "<script>if (a<b && c>d) {}</script><div>",
                "</div>",
            ),
            ("comments", "<!-- <div><div> --><div>", "</div>"),
            ("uppercase", "<DIV>", "</DIV>"),
            ("void children", "<div><br><img src=x>", "</div>"),
        ];
        for times in [1usize, 2, 5, 40] {
            for (label, open, close) in samples {
                let html = repeated(open, close, times);
                let scan = scan(&html);
                let exact = exact_depth(&html);
                assert!(
                    scan.max_depth + 8 >= exact,
                    "{label} x{times}: bound {} underestimates real depth {exact}",
                    scan.max_depth
                );
                assert!(!scan.work_exceeded, "{label} x{times} is not crafted");
            }
        }
    }

    #[test]
    fn normal_markup_stays_well_below_the_limit() {
        let article = std::str::from_utf8(include_bytes!(
            "../../../tests/fixtures/toutiao/article.json"
        ))
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(article).unwrap();
        let content = value["data"]["content"].as_str().unwrap();
        // Flat, well-formed markup never keeps more than one element open.
        assert_eq!(scan(content).max_depth, 1);

        // Long but shallow markup is fine: the bound follows nesting only.
        let tables = "<table><tbody><tr><td><p>text</p></td></tr></tbody></table>".repeat(600);
        let scan = scan(&tables);
        assert!(scan.max_depth <= 7, "depth {}", scan.max_depth);
        assert!(!scan.work_exceeded);
        assert_eq!(exact_depth(&tables), 7);
    }

    #[test]
    fn deep_nesting_is_rejected_before_the_parser_sees_it() {
        assert!(!exceeds("<div><p>x</p></div>", 2048));
        assert!(exceeds(&repeated("<div>", "</div>", 3000), 2048));
        // End tags that the parser ignores do not reduce the bound.
        assert!(exceeds(&repeated("<div></span>", "", 3000), 2048));
        // Formatting that an ancestor pops is re-created as nesting later.
        assert!(exceeds(
            &repeated("<div><b class=k><i class=k>", "</div>x", 3000),
            2048
        ));
    }

    #[test]
    fn crafted_end_tag_floods_stop_at_the_work_budget() {
        // Each `</span>` has to walk the whole stack before the cell blocks
        // it; no real markup repeats a stray end tag thousands of times.
        let mut html = String::from("<td>");
        html.push_str(&"<div>".repeat(300));
        html.push_str(&"</span>".repeat(4000));
        let scan = scan(&html);
        assert!(scan.work_exceeded);
        assert!(exceeds(&html, 2048));
    }
}
