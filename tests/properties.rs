//! Deterministic property-based tests for core invariants.

use mogu::media::{MediaDownloader, bmff::looks_like_bmff};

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
fn prop_bmff_never_panics_and_accepts_prefixed_ftyp() {
    let mut rng = Rng::new(0xB4FF_0001);

    for _ in 0..500 {
        let len = rng.gen_range(256);
        let buf = rng.gen_bytes(len);
        let _ = looks_like_bmff(&buf);
    }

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
            .expect("valid allowlist");
    let hosts = downloader.allowed_hosts();
    assert!(
        hosts
            .iter()
            .any(|host| host == "bilivideo.com" || host == ".bilivideo.com")
    );
    assert!(hosts.iter().any(|host| host == "cdn.example.com"));

    assert!(MediaDownloader::with_allowed_hosts(&dir, std::iter::empty::<&str>()).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
