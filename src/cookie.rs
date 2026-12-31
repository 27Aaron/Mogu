use serde_json::Value;

/// Normalize Cookie input: supports a Cookie header string or a JSON object.
pub fn normalize_cookie(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let without_prefix = if trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("cookie:"))
    {
        trimmed[7..].trim()
    } else {
        trimmed
    };
    if without_prefix.starts_with('{')
        && without_prefix.ends_with('}')
        && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(without_prefix)
    {
        return map
            .into_iter()
            .map(|(key, value)| {
                let value = match value {
                    Value::String(text) => text,
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                format!("{}={}", key.trim(), value)
            })
            .collect::<Vec<_>>()
            .join("; ");
    }
    without_prefix.to_owned()
}

/// Extract a single cookie value by name from a Cookie header string.
pub fn cookie_value(header: &str, name: &str) -> Option<String> {
    for part in header.split(';') {
        let part = part.trim();
        if let Some((key, value)) = part.split_once('=')
            && key.trim() == name
        {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_cookie_inputs() {
        assert_eq!(normalize_cookie(" a=1; b=2 "), "a=1; b=2");
        assert_eq!(normalize_cookie("Cookie: a=1"), "a=1");
        assert_eq!(normalize_cookie(r#"{"a":"1","b":2}"#), "a=1; b=2");
    }

    #[test]
    fn extracts_named_cookie_value() {
        let header = "guest_id=v1%3A123; ct0=abc123; auth_token=def456";
        assert_eq!(cookie_value(header, "ct0").as_deref(), Some("abc123"));
        assert_eq!(cookie_value(header, "missing"), None);
    }
}
