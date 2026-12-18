//! Pure-Rust Xiaohongshu guest device identifiers (`a1` and `webId`).

use std::{
    fmt::Write as _,
    time::{SystemTime, UNIX_EPOCH},
};

use md5::{Digest, Md5};
use rand::Rng;

const BASE36: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// Generates a 52-character `a1` browser fingerprint cookie (`hex_ts + rand + platform + crc32`).
pub(super) fn generate_a1() -> String {
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut rng = rand::thread_rng();
    let mut rand_part = String::with_capacity(30);
    for _ in 0..30 {
        rand_part.push(BASE36[rng.gen_range(0..36)] as char);
    }
    // Platform code "5" = PC web, "0000" reserved padding.
    let prefix = format!("{ts_ms:012x}{rand_part}50000");
    let checksum = crc32_ieee(prefix.as_bytes());
    let full = format!("{prefix}{checksum:08x}");
    full.chars().take(52).collect()
}

/// Derives the 32-character hex `webId` cookie from `a1`.
pub(super) fn generate_web_id(a1: &str) -> String {
    let digest = Md5::digest(a1.as_bytes());
    let mut hex = String::with_capacity(32);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}
