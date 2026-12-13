//! Fixed form fields and signing for the public Tieba thread request.

use std::collections::BTreeMap;

use md5::{Digest, Md5};

/// Reverse-engineered request salt. Keep it inside this adapter.
const SIGN_SALT: &str = "36770b1f34c9bbf2e7d1a99d2b82fa9e";

pub(super) type FormFields = BTreeMap<&'static str, String>;

pub(super) fn thread_fields(post_id: &str, tbs: &str) -> FormFields {
    let mut fields = FormFields::new();
    fields.insert("pn", "1".into());
    fields.insert("lz", "0".into());
    fields.insert("r", "2".into());
    fields.insert("mark_type", "0".into());
    fields.insert("back", "0".into());
    fields.insert("fr", "personalize_page".into());
    fields.insert("kz", post_id.into());
    fields.insert("session_request_times", "1".into());
    fields.insert("tbs", tbs.into());
    fields.insert("subapp_type", "pc".into());
    fields.insert("_client_type", "20".into());
    fields
}

/// Sorts fields by key, concatenates `k=v`, appends the salt, and returns the
/// MD5 hex digest.
pub(super) fn sign(fields: &FormFields) -> String {
    let mut input = String::with_capacity(fields.len() * 24);
    for (key, value) in fields {
        input.push_str(key);
        input.push('=');
        input.push_str(value);
    }
    input.push_str(SIGN_SALT);
    md5_hex(input.as_bytes())
}

fn md5_hex(data: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Md5::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_sorted_fields_with_the_fixed_salt() {
        let fields = thread_fields("123456", "TBS");
        assert_eq!(sign(&fields), "35157641a66fb17fb8857418127995e5");
    }

    #[test]
    fn field_values_are_used_verbatim() {
        let mut fields = thread_fields("9939510114", "abcdef");
        fields.insert("kz", "9939510114".into());
        let first = sign(&fields);
        fields.insert("tbs", "changed".into());
        assert_ne!(sign(&fields), first);
    }
}
