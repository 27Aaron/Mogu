//! Pure-Rust implementation of Zhihu's `x-zse-96` (v2.0) request signature.
//!
//! Pipeline:
//! 1. `source = [zse93, path_and_query, d_c0, (body), (x_zst_81)].join("+")`
//! 2. `digest = md5(source)` (lowercase hex, 32 chars)
//! 3. `plain = pkcs7_pad(digest[14..].as_bytes(), 16)` (32 bytes)
//! 4. `cipher = sm4_cbc(plain, pre_expanded_round_keys, iv)` (32 bytes)
//! 5. `blob = iv || cipher` (48 bytes = 384 bits = 64 sextets)
//! 6. Reverse sextet order, XOR with periodic mask, map through custom alphabet.
//! 7. Prefix with `"2.0_"`.

use md5::{Digest, Md5};
use rand::RngCore;
use url::Url;

pub(super) const ZSE_93: &str = "101_3_3.0";

const SM4_SBOX: [u8; 256] = [
    20, 223, 245, 7, 248, 2, 194, 209, 87, 6, 227, 253, 240, 128, 222, 91, 237, 9, 125, 157, 230,
    93, 252, 205, 90, 79, 144, 199, 159, 197, 186, 167, 39, 37, 156, 198, 38, 42, 43, 168, 217,
    153, 15, 103, 80, 189, 71, 191, 97, 84, 247, 95, 36, 69, 14, 35, 12, 171, 28, 114, 178, 148,
    86, 182, 32, 83, 158, 109, 22, 255, 94, 238, 151, 85, 77, 124, 254, 18, 4, 26, 123, 176, 232,
    193, 131, 172, 143, 142, 150, 30, 10, 146, 162, 62, 224, 218, 196, 229, 1, 192, 213, 27, 110,
    56, 231, 180, 138, 107, 242, 187, 54, 120, 19, 44, 117, 228, 215, 203, 53, 239, 251, 127, 81,
    11, 133, 96, 204, 132, 41, 115, 73, 55, 249, 147, 102, 48, 122, 145, 106, 118, 74, 190, 29, 16,
    174, 5, 177, 129, 63, 113, 99, 31, 161, 76, 246, 34, 211, 13, 60, 68, 207, 160, 65, 111, 82,
    165, 67, 169, 225, 57, 112, 244, 155, 51, 236, 200, 233, 58, 61, 47, 100, 137, 185, 64, 17, 70,
    234, 163, 219, 108, 170, 166, 59, 149, 52, 105, 24, 212, 78, 173, 45, 0, 116, 226, 119, 136,
    206, 135, 175, 195, 25, 92, 121, 208, 126, 139, 3, 75, 141, 21, 130, 98, 241, 40, 154, 66, 184,
    49, 181, 46, 243, 88, 101, 183, 8, 23, 72, 188, 104, 179, 210, 134, 250, 201, 164, 89, 216,
    202, 220, 50, 221, 152, 140, 33, 235, 214,
];

const SM4_ROUND_KEYS: [u32; 32] = [
    1170614578_i32 as u32,
    1024848638_i32 as u32,
    1413669199_i32 as u32,
    (-343334464_i32) as u32,
    (-766094290_i32) as u32,
    (-1373058082_i32) as u32,
    (-143119608_i32) as u32,
    (-297228157_i32) as u32,
    1933479194_i32 as u32,
    (-971186181_i32) as u32,
    (-406453910_i32) as u32,
    460404854_i32 as u32,
    (-547427574_i32) as u32,
    (-1891326262_i32) as u32,
    (-1679095901_i32) as u32,
    2119585428_i32 as u32,
    (-2029270069_i32) as u32,
    2035090028_i32 as u32,
    (-1521520070_i32) as u32,
    (-5587175_i32) as u32,
    (-77751101_i32) as u32,
    (-2094365853_i32) as u32,
    (-1243052806_i32) as u32,
    1579901135_i32 as u32,
    1321810770_i32 as u32,
    456816404_i32 as u32,
    (-1391643889_i32) as u32,
    (-229302305_i32) as u32,
    330002838_i32 as u32,
    (-788960546_i32) as u32,
    363569021_i32 as u32,
    (-1947871109_i32) as u32,
];

const CUSTOM_ALPHABET: &[u8] = b"6fpLRqJO8M/c3jnYxFkUVC4ZIG12SiH=5v0mXDazWBTsuw7QetbKdoPyAl+hN9rgE";
const SEXTET_MASKS: [u8; 16] = [58, 0, 0, 0, 0, 40, 3, 0, 0, 0, 32, 14, 0, 0, 0, 0];

fn tau_l(x: u32) -> u32 {
    let bytes = x.to_be_bytes();
    let sub = [
        SM4_SBOX[bytes[0] as usize],
        SM4_SBOX[bytes[1] as usize],
        SM4_SBOX[bytes[2] as usize],
        SM4_SBOX[bytes[3] as usize],
    ];
    let ec = u32::from_be_bytes(sub);
    ec ^ ec.rotate_left(2) ^ ec.rotate_left(10) ^ ec.rotate_left(18) ^ ec.rotate_left(24)
}

fn sm4_encrypt_block(block: [u8; 16]) -> [u8; 16] {
    let mut x = [0_u32; 36];
    x[0] = u32::from_be_bytes(block[0..4].try_into().unwrap());
    x[1] = u32::from_be_bytes(block[4..8].try_into().unwrap());
    x[2] = u32::from_be_bytes(block[8..12].try_into().unwrap());
    x[3] = u32::from_be_bytes(block[12..16].try_into().unwrap());

    for i in 0..32 {
        x[i + 4] = x[i] ^ tau_l(x[i + 1] ^ x[i + 2] ^ x[i + 3] ^ SM4_ROUND_KEYS[i]);
    }

    let mut out = [0_u8; 16];
    out[0..4].copy_from_slice(&x[35].to_be_bytes());
    out[4..8].copy_from_slice(&x[34].to_be_bytes());
    out[8..12].copy_from_slice(&x[33].to_be_bytes());
    out[12..16].copy_from_slice(&x[32].to_be_bytes());
    out
}

fn sm4_cbc_encrypt(plaintext: &[u8], iv: [u8; 16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(plaintext.len());
    let mut prev = iv;
    for chunk in plaintext.as_chunks::<16>().0 {
        let mut block = [0_u8; 16];
        for i in 0..16 {
            block[i] = chunk[i] ^ prev[i];
        }
        prev = sm4_encrypt_block(block);
        out.extend_from_slice(&prev);
    }
    out
}

fn custom_base64_48(blob: &[u8; 48]) -> String {
    let mut sextets = [0_u8; 64];
    for (k, slot) in sextets.iter_mut().enumerate() {
        let mut value = 0_u8;
        for j in 0..6 {
            let bit_index = 6 * k + j;
            let byte = blob[bit_index / 8];
            let bit = (byte >> (7 - (bit_index % 8))) & 1;
            value = (value << 1) | bit;
        }
        *slot = value;
    }

    let mut out = String::with_capacity(64);
    for g in 0..64 {
        let idx = (sextets[63 - g] ^ SEXTET_MASKS[g % 16]) as usize;
        out.push(CUSTOM_ALPHABET[idx] as char);
    }
    out
}

/// Computes the `x-zse-96` header value with a random 16-byte IV.
pub(super) fn sign_x_zse_96(url: &Url, params: &[(&str, &str)], d_c0: &str) -> String {
    let mut iv = [0_u8; 16];
    rand::thread_rng().fill_bytes(&mut iv);
    sign_x_zse_96_with_iv(url, params, d_c0, "", None, iv)
}

/// Deterministic signing entry point used by both production and golden vector tests.
pub(super) fn sign_x_zse_96_with_iv(
    url: &Url,
    params: &[(&str, &str)],
    d_c0: &str,
    body: &str,
    x_zst_81: Option<&str>,
    iv: [u8; 16],
) -> String {
    let mut path_and_query = url.path().to_owned();
    if !params.is_empty() {
        let query = params
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        path_and_query.push('?');
        path_and_query.push_str(&query);
    } else if let Some(q) = url.query() {
        path_and_query.push('?');
        path_and_query.push_str(q);
    }

    let mut parts = vec![ZSE_93, path_and_query.as_str(), d_c0];
    if !body.is_empty() {
        parts.push(body);
    }
    if let Some(zst) = x_zst_81
        && !zst.is_empty()
    {
        parts.push(zst);
    }
    let source = parts.join("+");

    let digest_bytes = Md5::digest(source.as_bytes());
    let mut digest_hex = String::with_capacity(32);
    for b in digest_bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut digest_hex, "{b:02x}");
    }

    let suffix = &digest_hex.as_bytes()[14..];
    let pad = 16 - (suffix.len() % 16);
    let mut plain = Vec::with_capacity(suffix.len() + pad);
    plain.extend_from_slice(suffix);
    plain.resize(suffix.len() + pad, pad as u8);

    let cipher = sm4_cbc_encrypt(&plain, iv);
    let mut blob = [0_u8; 48];
    blob[..16].copy_from_slice(&iv);
    blob[16..48].copy_from_slice(&cipher[..32]);

    format!("2.0_{}", custom_base64_48(&blob))
}
