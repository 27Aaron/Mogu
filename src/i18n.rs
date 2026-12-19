//! Internationalization (i18n) catalog and locale management.
//!
//! Supported locales:
//! - `en`: English (default)
//! - `zh-TW`: Traditional Chinese (Taiwan terminology)
//! - `zh-CN`: Simplified Chinese (Mainland China terminology)
//! - `ru`: Russian
//! - `ja`: Japanese
//!
//! All five locale catalogs live under `locales/` and are embedded at compile
//! time via `include_str!`.

use std::{
    collections::HashMap,
    env, fmt,
    sync::{
        OnceLock,
        atomic::{AtomicU8, Ordering},
    },
};

use serde::{Deserialize, Serialize};

const ZH_TW_JSON: &str = include_str!("../locales/zh-TW.json");
const ZH_CN_JSON: &str = include_str!("../locales/zh-CN.json");
const EN_JSON: &str = include_str!("../locales/en.json");
const RU_JSON: &str = include_str!("../locales/ru.json");
const JA_JSON: &str = include_str!("../locales/ja.json");

/// Supported runtime display locales.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum Locale {
    /// Traditional Chinese (Taiwan).
    #[serde(rename = "zh-TW")]
    ZhTw = 0,
    /// Simplified Chinese (Mainland China).
    #[serde(rename = "zh-CN")]
    ZhCn = 1,
    /// English. Default locale.
    #[default]
    #[serde(rename = "en")]
    En = 2,
    /// Russian.
    #[serde(rename = "ru")]
    Ru = 3,
    /// Japanese.
    #[serde(rename = "ja")]
    Ja = 4,
}

impl Locale {
    /// Every supported locale in canonical display order.
    pub const ALL: [Self; 5] = [Self::En, Self::ZhTw, Self::ZhCn, Self::Ru, Self::Ja];

    /// Canonical BCP 47 locale tag.
    pub const fn code(self) -> &'static str {
        match self {
            Self::ZhTw => "zh-TW",
            Self::ZhCn => "zh-CN",
            Self::En => "en",
            Self::Ru => "ru",
            Self::Ja => "ja",
        }
    }

    /// HTML `lang` attribute value for rendered pages.
    pub const fn html_lang(self) -> &'static str {
        match self {
            Self::ZhTw => "zh-Hant",
            Self::ZhCn => "zh-Hans",
            Self::En => "en",
            Self::Ru => "ru",
            Self::Ja => "ja",
        }
    }

    /// Native display name of this locale.
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::ZhTw => "繁體中文",
            Self::ZhCn => "简体中文",
            Self::En => "English",
            Self::Ru => "Русский",
            Self::Ja => "日本語",
        }
    }

    /// Parses a locale code, POSIX `LANG` string (e.g. `zh_CN.UTF-8`,
    /// `en_US.UTF-8`, `ru_RU.UTF-8`, `ja_JP.UTF-8`), or common shorthand.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        // Strip POSIX encoding (`.UTF-8`) and modifier (`@euro`) suffixes.
        let base = trimmed
            .split(['.', '@'])
            .next()
            .unwrap_or(trimmed)
            .trim()
            .to_ascii_lowercase()
            .replace('_', "-");

        match base.as_str() {
            "zh-tw" | "zh-hk" | "zh-mo" | "zh-hant" | "zh-hant-tw" | "zh-hant-hk"
            | "zh-hant-mo" | "tw" | "hant" => Some(Self::ZhTw),
            "zh-cn" | "zh-sg" | "zh-hans" | "zh-hans-cn" | "zh-hans-sg" | "zh" | "cn" | "hans" => {
                Some(Self::ZhCn)
            }
            "en" => Some(Self::En),
            "ru" => Some(Self::Ru),
            "ja" | "jp" => Some(Self::Ja),
            other if other.starts_with("en-") => Some(Self::En),
            other if other.starts_with("ru-") => Some(Self::Ru),
            other if other.starts_with("ja-") => Some(Self::Ja),
            other if other.starts_with("zh-hant-") => Some(Self::ZhTw),
            other if other.starts_with("zh-hans-") => Some(Self::ZhCn),
            _ => None,
        }
    }

    /// Detects the preferred locale from `MOGU_LANG`, `LC_ALL`, `LC_MESSAGES`,
    /// and `LANG` in priority order, falling back to `Locale::En`.
    pub fn detect_from_env() -> Self {
        for var in ["MOGU_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(value) = env::var(var) {
                let trimmed = value.trim();
                if trimmed.is_empty()
                    || trimmed.eq_ignore_ascii_case("C")
                    || trimmed.eq_ignore_ascii_case("POSIX")
                    || trimmed.to_ascii_uppercase().starts_with("C.")
                {
                    continue;
                }
                if let Some(locale) = Self::parse(trimmed) {
                    return locale;
                }
            }
        }
        Self::default()
    }

    const fn index(self) -> usize {
        self as usize
    }

    fn from_raw(raw: u8) -> Self {
        match raw {
            0 => Self::ZhTw,
            1 => Self::ZhCn,
            2 => Self::En,
            3 => Self::Ru,
            4 => Self::Ja,
            _ => Self::En,
        }
    }
}

impl fmt::Display for Locale {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code())
    }
}

static ACTIVE_LOCALE: AtomicU8 = AtomicU8::new(Locale::En as u8);

static CATALOGS: [OnceLock<HashMap<String, String>>; 5] = [
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
];

fn catalog_for(locale: Locale) -> &'static HashMap<String, String> {
    let raw = match locale {
        Locale::ZhTw => ZH_TW_JSON,
        Locale::ZhCn => ZH_CN_JSON,
        Locale::En => EN_JSON,
        Locale::Ru => RU_JSON,
        Locale::Ja => JA_JSON,
    };
    CATALOGS[locale.index()].get_or_init(|| parse_catalog(locale.code(), raw))
}

fn parse_catalog(code: &str, json: &str) -> HashMap<String, String> {
    serde_json::from_str(json)
        .unwrap_or_else(|error| panic!("embedded locale catalog `{code}` is invalid JSON: {error}"))
}

/// Returns the currently active process-wide display locale.
pub fn current_locale() -> Locale {
    Locale::from_raw(ACTIVE_LOCALE.load(Ordering::Relaxed))
}

/// Sets the active process-wide display locale.
pub fn set_locale(locale: Locale) {
    ACTIVE_LOCALE.store(locale as u8, Ordering::Relaxed);
}

/// Detects the locale from environment variables, activates it, and returns it.
pub fn init_locale_from_env() -> Locale {
    let locale = Locale::detect_from_env();
    set_locale(locale);
    locale
}

/// Looks up a translation key in the active locale, falling back to `en`.
pub fn try_t(key: &str) -> Option<&'static str> {
    try_t_for(current_locale(), key)
}

/// Looks up a translation key in a specific `locale`, falling back to `en`.
pub fn try_t_for(locale: Locale, key: &str) -> Option<&'static str> {
    catalog_for(locale)
        .get(key)
        .or_else(|| {
            (locale != Locale::En)
                .then(|| catalog_for(Locale::En).get(key))
                .flatten()
        })
        .map(String::as_str)
}

/// Translates `key` in the active locale, returning `key` itself if missing.
pub fn t(key: &'static str) -> &'static str {
    try_t(key).unwrap_or(key)
}

/// Translates `key` in a specific `locale`, returning `key` itself if missing.
pub fn t_for(locale: Locale, key: &'static str) -> &'static str {
    try_t_for(locale, key).unwrap_or(key)
}

/// Translates `key` in the active locale and interpolates `{name}` placeholders.
pub fn tf(key: &'static str, args: &[(&str, &str)]) -> String {
    format_template(t(key), args)
}

/// Translates `key` in a specific `locale` and interpolates `{name}` placeholders.
pub fn tf_for(locale: Locale, key: &'static str, args: &[(&str, &str)]) -> String {
    format_template(t_for(locale, key), args)
}

/// Performs single-pass `{name}` placeholder substitution so dynamic argument
/// values containing `{...}` are never re-expanded.
fn format_template(template: &str, args: &[(&str, &str)]) -> String {
    if args.is_empty() || !template.contains('{') {
        return template.to_owned();
    }
    let mut output = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        output.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('}') {
            let name = &after_open[..close];
            if let Some((_, value)) = args.iter().find(|(k, _)| *k == name) {
                output.push_str(value);
            } else {
                output.push('{');
                output.push_str(name);
                output.push('}');
            }
            rest = &after_open[close + 1..];
        } else {
            output.push('{');
            rest = after_open;
        }
    }
    output.push_str(rest);
    output
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn extract_placeholders(template: &str) -> BTreeSet<String> {
        let mut placeholders = BTreeSet::new();
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            let after_open = &rest[open + 1..];
            if let Some(close) = after_open.find('}') {
                let name = &after_open[..close];
                if !name.is_empty()
                    && name
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                {
                    placeholders.insert(name.to_owned());
                }
                rest = &after_open[close + 1..];
            } else {
                break;
            }
        }
        placeholders
    }

    #[test]
    fn parses_standard_locale_tags_and_posix_values() {
        assert_eq!(Locale::parse("zh-TW"), Some(Locale::ZhTw));
        assert_eq!(Locale::parse("zh_TW.UTF-8"), Some(Locale::ZhTw));
        assert_eq!(Locale::parse("zh-Hant"), Some(Locale::ZhTw));
        assert_eq!(Locale::parse("zh-HK"), Some(Locale::ZhTw));
        assert_eq!(Locale::parse("zh-CN"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse("zh_CN.UTF-8"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse("zh-Hans"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse("zh"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse("en"), Some(Locale::En));
        assert_eq!(Locale::parse("en_US.UTF-8"), Some(Locale::En));
        assert_eq!(Locale::parse("en-GB"), Some(Locale::En));
        assert_eq!(Locale::parse("ru"), Some(Locale::Ru));
        assert_eq!(Locale::parse("ru_RU.UTF-8"), Some(Locale::Ru));
        assert_eq!(Locale::parse("ja"), Some(Locale::Ja));
        assert_eq!(Locale::parse("ja_JP.UTF-8"), Some(Locale::Ja));
        assert_eq!(Locale::parse("jp"), Some(Locale::Ja));
        assert_eq!(Locale::parse(""), None);
        assert_eq!(Locale::parse("fr-FR"), None);
    }

    #[test]
    fn format_template_is_single_pass() {
        let rendered = format_template("hello {a} and {b}", &[("a", "{b}"), ("b", "world")]);
        assert_eq!(rendered, "hello {b} and world");
    }

    #[test]
    fn all_five_locale_catalogs_share_identical_keys_and_placeholders() {
        let baseline = catalog_for(Locale::ZhTw);
        assert!(!baseline.is_empty(), "zh-TW catalog must not be empty");

        let baseline_keys: BTreeSet<&str> = baseline.keys().map(String::as_str).collect();
        for locale in Locale::ALL {
            let catalog = catalog_for(locale);
            let keys: BTreeSet<&str> = catalog.keys().map(String::as_str).collect();
            let missing: Vec<_> = baseline_keys.difference(&keys).copied().collect();
            let extra: Vec<_> = keys.difference(&baseline_keys).copied().collect();
            assert!(
                missing.is_empty(),
                "locale `{}` is missing keys: {missing:?}",
                locale.code()
            );
            assert!(
                extra.is_empty(),
                "locale `{}` has unexpected extra keys: {extra:?}",
                locale.code()
            );

            for (key, value) in catalog {
                assert!(
                    !value.trim().is_empty(),
                    "locale `{}` has an empty value for key `{key}`",
                    locale.code()
                );
                let expected = extract_placeholders(&baseline[key]);
                let actual = extract_placeholders(value);
                assert_eq!(
                    actual,
                    expected,
                    "placeholder mismatch for key `{key}` in locale `{}`",
                    locale.code()
                );
            }
        }
    }

    #[test]
    fn lookup_for_each_locale_returns_translated_strings() {
        assert_eq!(
            t_for(Locale::ZhTw, "err.not_found"),
            "內容不存在、已刪除或不可見"
        );
        assert_eq!(
            t_for(Locale::ZhCn, "err.not_found"),
            "内容不存在、已删除或不可见"
        );
        assert_ne!(
            t_for(Locale::En, "err.not_found"),
            t_for(Locale::ZhTw, "err.not_found")
        );
        assert_ne!(
            t_for(Locale::Ru, "err.not_found"),
            t_for(Locale::En, "err.not_found")
        );
        assert_ne!(
            t_for(Locale::Ja, "err.not_found"),
            t_for(Locale::ZhTw, "err.not_found")
        );
    }
}
