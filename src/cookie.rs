use crate::json::Json;

pub fn normalize_cookie(raw: &str) -> String {
    let t = raw.trim();
    let body = match t.get(..7) {
        Some(p) if p.eq_ignore_ascii_case("cookie:") => t[7..].trim(),
        _ => t,
    };
    if let Some(obj) = Json::parse_object(body.as_bytes()) {
        let mut pairs = Vec::new();
        for (k, v) in obj.fields() {
            let val = (!v.0.starts_with(b"null"))
                .then(|| v.as_scalar_str())
                .flatten();
            pairs.push(format!("{}={}", k.trim(), val.as_deref().unwrap_or("")));
        }
        if !pairs.is_empty() || body == "{}" {
            return pairs.join("; ");
        }
    }
    body.to_owned()
}

pub fn cookie_value(header: &str, name: &str) -> Option<String> {
    header.split(';').find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        let v = v.trim();
        (k.trim() == name && !v.is_empty()).then(|| v.to_owned())
    })
}

pub(crate) fn normalized_opt(c: Option<&str>) -> Option<String> {
    c.map(normalize_cookie).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_helpers() {
        assert_eq!(normalize_cookie(" a=1; b=2 "), "a=1; b=2");
        assert_eq!(normalize_cookie("Cookie: a=1"), "a=1");
        assert_eq!(normalize_cookie(r#"{"a":"1","b":2}"#), "a=1; b=2");
        let h = "guest_id=v1%3A123; ct0=abc123; auth_token=def456";
        assert_eq!(cookie_value(h, "ct0").as_deref(), Some("abc123"));
        assert_eq!(cookie_value(h, "missing"), None);
    }
}
