//! Deterministic property-based tests for core invariants and fixed bugs.
//!
//! Covers:
//! - Auth cookie header injection & Debug redaction (`0e5c7a2`)
//! - Dotenv upsert round-trip & deduplication (`0e5c7a2`)
//! - Media host allowlist normalization
//! - ISO BMFF prefix parser safety & termination (`908a419`)
//! - PlatformId parse bijection
//!
//! The Weixin Channels ISAAC-64 keystream and share URL extraction are covered
//! by the unit tests in `src/platforms/weixin_channels/decrypt.rs` and
//! `src/url/extract.rs`, not here.

use mogu::{
    PlatformId,
    auth::{CookieCredential, upsert_dotenv_var},
    media::{MediaDownloader, bmff::looks_like_bmff},
};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }

    fn gen_bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next_u64() as u8).collect()
    }
}

#[test]
fn prop_platform_id_parse_bijection() {
    for id in PlatformId::ALL {
        let s = id.as_str();
        assert_eq!(PlatformId::parse(s), Some(id));
    }
    assert_eq!(PlatformId::parse(""), None);
}

#[test]
fn prop_cookie_credential_rejects_control_chars_and_redacts_debug() {
    let mut rng = Rng::new(0xC00C_1E55);
    let alphabet = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789=;_- ";

    for _ in 0..200 {
        let len = 1 + rng.gen_range(64);
        let mut raw = String::with_capacity(len);
        for _ in 0..len {
            raw.push(alphabet[rng.gen_range(alphabet.len())] as char);
        }
        // Inject a secret token to verify Debug redaction.
        let secret = format!("tok_{}", rng.next_u64());
        let valid = format!("sid={secret}; {raw}");
        if let Some(cred) = CookieCredential::new(&valid) {
            let dbg = format!("{cred:?}");
            assert!(!dbg.contains(&secret), "Debug leaked secret: {dbg}");
        }

        // Inject CR, LF, or NUL -> must always be rejected.
        for bad in ['\r', '\n', '\0'] {
            let poisoned = format!("a=1{bad}b=2");
            assert!(
                CookieCredential::new(&poisoned).is_none(),
                "must reject control char {bad:?}"
            );
        }
    }
}

#[test]
fn prop_dotenv_upsert_round_trips_and_deduplicates() {
    let mut rng = Rng::new(0xD07E_4F01);
    let chars: Vec<char> = "abcXYZ0123456789= ;'\"#$\\/_-!@".chars().collect();
    let dir = std::env::temp_dir().join(format!("mogu-prop-dotenv-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(".env.local");

    for i in 0..50 {
        let len = 1 + rng.gen_range(40);
        let val: String = (0..len)
            .map(|_| chars[rng.gen_range(chars.len())])
            .collect();
        let key = "PROP_TEST_KEY";
        upsert_dotenv_var(&path, key, &val).expect("upsert succeeds");

        let content = std::fs::read_to_string(&path).expect("read .env.local");
        let occurrences = content
            .lines()
            .filter(|line| line.starts_with(&format!("{key}=")))
            .count();
        assert_eq!(
            occurrences, 1,
            "iteration {i}: duplicate keys in .env.local"
        );
        // What the CLI loads back must be exactly what was written.
        let loaded: Vec<(String, String)> = dotenvy::from_path_iter(&path)
            .expect("parse .env.local")
            .map(|entry| entry.expect("valid entry"))
            .collect();
        assert_eq!(
            loaded,
            vec![(key.to_owned(), val.clone())],
            "iteration {i}: value did not round-trip"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prop_bmff_never_panics_and_accepts_prefixed_ftyp() {
    let mut rng = Rng::new(0xB4FF_0001);

    // Arbitrary random bytes must never panic and must terminate.
    for _ in 0..500 {
        let len = rng.gen_range(256);
        let buf = rng.gen_bytes(len);
        let _ = looks_like_bmff(&buf);
    }

    // 0..=15 `free` boxes followed by an `ftyp` box must always be accepted.
    for prefix_boxes in 0..16 {
        let mut data = Vec::new();
        for _ in 0..prefix_boxes {
            let payload_len = rng.gen_range(32);
            let box_size = (8 + payload_len) as u32;
            data.extend_from_slice(&box_size.to_be_bytes());
            data.extend_from_slice(b"free");
            data.extend_from_slice(&rng.gen_bytes(payload_len));
        }
        data.extend_from_slice(&16_u32.to_be_bytes());
        data.extend_from_slice(b"ftyp");
        data.extend_from_slice(b"isom\0\0\0\0");
        assert!(
            looks_like_bmff(&data),
            "failed with {prefix_boxes} prefix boxes"
        );
    }
}

#[test]
fn prop_downloader_host_allowlist_normalizes_and_rejects_empty() {
    let dir = std::env::temp_dir().join(format!("mogu-prop-dl-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);

    let downloader =
        MediaDownloader::with_allowed_hosts(&dir, [".BILIVIDEO.COM", "CDN.EXAMPLE.COM"])
            .expect("allowlist");
    assert!(downloader.allowed_hosts().contains(".bilivideo.com"));
    assert!(downloader.allowed_hosts().contains("cdn.example.com"));

    assert!(MediaDownloader::with_allowed_hosts(&dir, ["", "   "]).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
