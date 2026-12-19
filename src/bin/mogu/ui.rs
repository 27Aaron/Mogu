//! Terminal output, progress animation, and display-width helpers.

use std::{
    env,
    io::{self, IsTerminal, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use unicode_width::UnicodeWidthStr;

const GREEN: &str = "\x1b[32m";
const RED: &str = "\x1b[31m";
const CYAN: &str = "\x1b[36m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

const ICON_OK: &str = "✓";
const ICON_ERR: &str = "✗";
const FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub const ACTION_WIDTH: usize = 16;

const REVEAL_SPIN_FRAMES: usize = 3;
const REVEAL_SPIN_MS: u64 = 22;
const REVEAL_GAP_MS: u64 = 16;

/// Returns whether human-oriented terminal output is available.
pub fn interactive(json: bool) -> bool {
    !json && io::stdout().is_terminal() && io::stderr().is_terminal()
}

fn stdout_tty() -> bool {
    io::stdout().is_terminal()
}

pub(crate) fn stdout_color() -> bool {
    stdout_tty() && colors_allowed()
}

fn stderr_color() -> bool {
    io::stderr().is_terminal() && colors_allowed()
}

fn colors_allowed() -> bool {
    env::var_os("NO_COLOR").is_none()
}

/// Removes characters a terminal would interpret or that mislead the eye.
///
/// Post text comes from upstream and is untrusted. Escape sequences in a title
/// can rewrite the screen, spawn a hyperlink, or overwrite the clipboard, and
/// bidi overrides can make a title read differently from how it is stored.
/// Zero-width joiners stay: they carry emoji, not control.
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

pub fn status_row(tone: RowTone, action: &str, detail: impl AsRef<str>) {
    let action_aligned = pad_display(action, ACTION_WIDTH);
    let detail = sanitize(detail.as_ref());
    if stdout_color() {
        let icon = match tone {
            RowTone::Ok => format!("{GREEN}{ICON_OK}{RESET}"),
            RowTone::Err => format!("{RED}{ICON_ERR}{RESET}"),
            RowTone::Note => format!("{DIM}·{RESET}"),
        };
        println!("{icon}  {action_aligned}  {detail}");
    } else {
        let icon = match tone {
            RowTone::Ok => ICON_OK,
            RowTone::Err => ICON_ERR,
            RowTone::Note => "·",
        };
        println!("{icon}  {action_aligned}  {detail}");
    }
    let _ = io::stdout().flush();
}

pub fn sub(detail: impl AsRef<str>) {
    let blank = " ".repeat(ACTION_WIDTH);
    if stdout_color() {
        println!("{DIM}   {blank}  {}{RESET}", sanitize(detail.as_ref()));
    } else {
        println!("   {blank}  {}", sanitize(detail.as_ref()));
    }
    let _ = io::stdout().flush();
}

/// Animates one success row when stdout is a terminal.
pub async fn reveal_ok(action: &str, detail: impl AsRef<str>) {
    let detail = &sanitize(detail.as_ref());
    if !stdout_tty() {
        ok(action, detail);
        return;
    }

    let action_aligned = pad_display(action, ACTION_WIDTH);
    let color = stdout_color();
    for frame in FRAMES.iter().cycle().take(REVEAL_SPIN_FRAMES) {
        if color {
            print!("\r{CYAN}{frame}{RESET}  {action_aligned}  {detail}   ");
        } else {
            print!("\r{frame}  {action_aligned}  {detail}   ");
        }
        let _ = io::stdout().flush();
        tokio::time::sleep(Duration::from_millis(REVEAL_SPIN_MS)).await;
    }
    print!("\r\x1b[2K");
    ok(action, detail);
    tokio::time::sleep(Duration::from_millis(REVEAL_GAP_MS)).await;
}

/// Animates a sequence of success rows.
pub async fn reveal_ok_rows(rows: impl IntoIterator<Item = (String, String)>) {
    for (action, detail) in rows {
        reveal_ok(&action, detail).await;
    }
}

pub async fn reveal_sub(detail: impl AsRef<str>) {
    sub(detail);
    if stdout_tty() {
        tokio::time::sleep(Duration::from_millis(REVEAL_GAP_MS / 2)).await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowTone {
    Ok,
    Err,
    Note,
}

pub fn section(title: &str) {
    println!("\n{}", sanitize(title));
    let _ = io::stdout().flush();
}

pub fn platform_row(id: &str, name: &str, note: &str) {
    platform_status_row(RowTone::Ok, id, name, note);
}

pub fn platform_status_row(tone: RowTone, id: &str, name: &str, note: &str) {
    let name_width = mogu::PlatformId::ALL
        .iter()
        .map(|platform| display_width(platform.display_name()))
        .max()
        .unwrap_or(14)
        .max(14);
    let id_aligned = pad_display(id, ACTION_WIDTH);
    let name_aligned = pad_display(name, name_width);
    let note = sanitize(note);
    if stdout_color() {
        let (icon, note_styled) = match tone {
            RowTone::Ok => (
                format!("{GREEN}{ICON_OK}{RESET}"),
                format!("{DIM}{note}{RESET}"),
            ),
            RowTone::Err => (format!("{RED}{ICON_ERR}{RESET}"), note),
            RowTone::Note => (format!("{DIM}·{RESET}"), format!("{DIM}{note}{RESET}")),
        };
        println!("{icon}  {id_aligned}  {name_aligned}  ·  {note_styled}");
    } else {
        let icon = match tone {
            RowTone::Ok => ICON_OK,
            RowTone::Err => ICON_ERR,
            RowTone::Note => "·",
        };
        println!("{icon}  {id_aligned}  {name_aligned}  ·  {note}");
    }
    let _ = io::stdout().flush();
}

/// Returns the Unicode terminal width of `text`.
pub fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Right-pads `text` to `width` terminal columns.
pub fn pad_display(text: &str, width: usize) -> String {
    let w = display_width(text);
    if w >= width {
        text.to_owned()
    } else {
        format!("{text}{}", " ".repeat(width - w))
    }
}

/// Left-pads `text` to `width` terminal columns.
pub fn pad_display_left(text: &str, width: usize) -> String {
    let w = display_width(text);
    if w >= width {
        text.to_owned()
    } else {
        format!("{}{text}", " ".repeat(width - w))
    }
}

/// Background spinner for long-running commands.
pub struct Spinner {
    stop: Arc<AtomicBool>,
    message: Arc<Mutex<String>>,
    handle: Option<tokio::task::JoinHandle<()>>,
    active: bool,
}

impl Spinner {
    pub fn start(message: impl Into<String>) -> Self {
        let message = message.into();
        if !io::stderr().is_terminal() {
            return Self {
                stop: Arc::new(AtomicBool::new(true)),
                message: Arc::new(Mutex::new(message)),
                handle: None,
                active: false,
            };
        }

        let stop = Arc::new(AtomicBool::new(false));
        let text = Arc::new(Mutex::new(message));
        let flag = Arc::clone(&stop);
        let label = Arc::clone(&text);
        let color = stderr_color();
        let handle = tokio::spawn(async move {
            let mut frame = 0usize;
            while !flag.load(Ordering::Relaxed) {
                let glyph = FRAMES[frame % FRAMES.len()];
                {
                    let message = label.lock();
                    let message = message.as_deref().map(String::as_str).unwrap_or_default();
                    if color {
                        eprint!("\r{CYAN}{glyph}{RESET}  {message}   ");
                    } else {
                        eprint!("\r{glyph}  {message}   ");
                    }
                    let _ = io::stderr().flush();
                }
                frame = frame.wrapping_add(1);
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        });

        Self {
            stop,
            message: text,
            handle: Some(handle),
            active: true,
        }
    }

    pub fn label(&self) -> SpinnerLabel {
        SpinnerLabel {
            message: Arc::clone(&self.message),
        }
    }

    async fn stop_and_clear(&mut self) {
        if !self.active {
            return;
        }
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.await;
        }
        eprint!("\r\x1b[2K");
        let _ = io::stderr().flush();
        self.active = false;
    }

    /// Stops the spinner and prints success.
    pub async fn finish_ok(mut self, action: &str, detail: impl AsRef<str>) {
        self.stop_and_clear().await;
        reveal_ok(action, detail).await;
    }

    /// Stops the spinner without output.
    pub async fn finish_silent(mut self) {
        self.stop_and_clear().await;
    }

    pub async fn finish_err(mut self, action: &str, detail: impl AsRef<str>) {
        self.stop_and_clear().await;
        err(action, detail);
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        if self.active {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                handle.abort();
            }
            eprint!("\r\x1b[2K");
            let _ = io::stderr().flush();
            self.active = false;
        }
    }
}

#[derive(Clone)]
pub struct SpinnerLabel {
    message: Arc<Mutex<String>>,
}

impl SpinnerLabel {
    pub fn set(&self, message: impl Into<String>) {
        if let Ok(mut guard) = self.message.lock() {
            *guard = message.into();
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let n = bytes as f64;
    if n >= GB {
        format!("{:.2} GB", n / GB)
    } else if n >= MB {
        format!("{:.1} MB", n / MB)
    } else if n >= KB {
        format!("{:.0} KB", n / KB)
    } else {
        format!("{bytes} B")
    }
}

/// One spinner row: `prefix`, whole-percent progress, and transferred bytes.
pub fn download_progress_label(prefix: &str, percent: u8, downloaded: u64, total: u64) -> String {
    format!(
        "{prefix}  {percent:>3}%  ·  {} / {}",
        format_bytes(downloaded),
        format_bytes(total)
    )
}

pub fn one_line(text: &str, max_chars: usize) -> String {
    // Split on whitespace before stripping control characters so newlines and
    // tabs separate words instead of gluing adjacent lines together.
    let mut words = text
        .split_whitespace()
        .map(sanitize)
        .filter(|word| !word.is_empty());
    let mut collapsed = words.next().unwrap_or_default();
    for word in words {
        collapsed.push(' ');
        collapsed.push_str(&word);
    }
    if max_chars == 0 {
        return collapsed;
    }

    let mut chars = collapsed.char_indices();
    let Some((truncate_at, _)) = chars.nth(max_chars - 1) else {
        return collapsed;
    };
    if chars.next().is_none() {
        return collapsed;
    }
    collapsed.truncate(truncate_at);
    collapsed.push('…');
    collapsed
}

#[cfg(test)]
mod tests {
    use super::{display_width, one_line, pad_display};

    #[test]
    fn display_width_handles_wide_and_combining_characters() {
        assert_eq!(display_width("abc"), 3);
        assert_eq!(display_width("你好"), 4);
        assert_eq!(display_width("e\u{301}"), 1);
        assert_eq!(pad_display("好", 4), "好  ");
    }

    #[test]
    fn sanitize_strips_terminal_controls_and_bidi_overrides() {
        use super::sanitize;
        assert_eq!(sanitize("a\u{1b}[2Jb"), "a[2Jb");
        assert_eq!(sanitize("x\u{9b}31my"), "x31my");
        assert_eq!(sanitize("tab\tline\n"), "tabline");
        assert_eq!(sanitize("\u{202E}gnp.exe"), "gnp.exe");
        assert_eq!(sanitize("\u{2066}hide\u{2069}"), "hide");
        // Legitimate text, including emoji sequences, is left alone.
        assert_eq!(sanitize("你好 👩\u{200d}💻 ok"), "你好 👩\u{200d}💻 ok");
    }

    #[test]
    fn one_line_collapses_and_truncates_unicode_without_extra_spaces() {
        assert_eq!(one_line("  hello\n  world  ", 20), "hello world");
        assert_eq!(one_line("hello\nworld", 20), "hello world");
        assert_eq!(one_line("第一段\n\n第二段", 20), "第一段 第二段");
        assert_eq!(one_line("a\t\u{1b}\tb", 20), "a b");
        assert_eq!(one_line("你好世界", 3), "你好…");
        assert_eq!(one_line("abc", 3), "abc");
        assert_eq!(one_line("abc", 1), "…");
        assert_eq!(one_line("abc", 0), "abc");
    }
}
