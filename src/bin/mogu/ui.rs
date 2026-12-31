//! Terminal output helpers.

use std::{
    env,
    io::{self, IsTerminal, Write},
};
use unicode_width::UnicodeWidthStr;

const GREEN: &str = "\x1b[32m";
const RED: &str = "\x1b[31m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

const ICON_OK: &str = "✓";
const ICON_ERR: &str = "✗";

pub const ACTION_WIDTH: usize = 16;

fn stdout_tty() -> bool {
    io::stdout().is_terminal()
}

fn stderr_color() -> bool {
    io::stderr().is_terminal() && env::var_os("NO_COLOR").is_none()
}

fn stdout_color() -> bool {
    stdout_tty() && env::var_os("NO_COLOR").is_none()
}

/// Removes characters a terminal would interpret or that mislead the eye.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control() && !is_bidi_override(*ch))
        .collect()
}

fn is_bidi_override(ch: char) -> bool {
    matches!(ch, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

pub fn ok(action: &str, detail: impl AsRef<str>) {
    let action_aligned = pad_display(action, ACTION_WIDTH);
    if stdout_color() {
        println!(
            "{GREEN}{ICON_OK}{RESET}  {action_aligned}  {}",
            sanitize(detail.as_ref())
        );
    } else {
        println!("{ICON_OK}  {action_aligned}  {}", sanitize(detail.as_ref()));
    }
    let _ = io::stdout().flush();
}

pub fn err(action: &str, detail: impl AsRef<str>) {
    let action_aligned = pad_display(action, ACTION_WIDTH);
    if stderr_color() {
        eprintln!(
            "{RED}{ICON_ERR}{RESET}  {action_aligned}  {}",
            sanitize(detail.as_ref())
        );
    } else {
        eprintln!(
            "{ICON_ERR}  {action_aligned}  {}",
            sanitize(detail.as_ref())
        );
    }
    let _ = io::stderr().flush();
}

pub fn note(message: impl AsRef<str>) {
    let blank = " ".repeat(ACTION_WIDTH);
    if stderr_color() {
        eprintln!("{DIM}·{RESET}  {blank}  {}", sanitize(message.as_ref()));
    } else {
        eprintln!("·  {blank}  {}", sanitize(message.as_ref()));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowTone {
    Ok,
    Note,
}

pub fn status_row(tone: RowTone, action: &str, detail: impl AsRef<str>) {
    let action_aligned = pad_display(action, ACTION_WIDTH);
    let detail = sanitize(detail.as_ref());
    if stdout_color() {
        let icon = match tone {
            RowTone::Ok => format!("{GREEN}{ICON_OK}{RESET}"),
            RowTone::Note => format!("{DIM}·{RESET}"),
        };
        println!("{icon}  {action_aligned}  {detail}");
    } else {
        let icon = match tone {
            RowTone::Ok => ICON_OK,
            RowTone::Note => "·",
        };
        println!("{icon}  {action_aligned}  {detail}");
    }
    let _ = io::stdout().flush();
}

pub fn section(title: &str) {
    println!("\n{}", sanitize(title));
    let _ = io::stdout().flush();
}

pub fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

pub fn pad_display(text: &str, width: usize) -> String {
    let text_width = display_width(text);
    if text_width >= width {
        return text.to_owned();
    }
    format!("{text}{}", " ".repeat(width - text_width))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_width_handles_wide_and_combining_characters() {
        assert_eq!(display_width("你好"), 4);
        assert_eq!(display_width("abc"), 3);
        assert_eq!(pad_display("好", 4), "好  ");
    }

    #[test]
    fn sanitize_strips_terminal_controls_and_bidi_overrides() {
        assert_eq!(sanitize("hello\u{1b}[31m\u{202e}world"), "hello[31mworld");
        assert_eq!(sanitize("你好 👩‍💻 ok"), "你好 👩‍💻 ok");
    }
}
