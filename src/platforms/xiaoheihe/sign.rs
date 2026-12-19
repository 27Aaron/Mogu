use std::{
    collections::BTreeMap,
    fmt::Write as _,
    io::Write as _,
    time::{SystemTime, UNIX_EPOCH},
};

use aes::{
    Aes128,
    cipher::{BlockCipherEncrypt, KeyInit as AesKeyInit},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use des::{
    TdesEde3,
    cipher::{BlockEncrypt as DesBlockEncrypt, KeyInit as DesKeyInit, generic_array::GenericArray},
};
use flate2::{Compression, GzBuilder};
use md5::{Digest, Md5};
use rand::Rng;
use reqwest::Client;
use rsa::{Pkcs1v15Encrypt, RsaPublicKey, pkcs8::DecodePublicKey};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::{Error, Result, platforms::util::map_network_error};

const CHAR_TABLE: &[u8] = b"AB45STUVWZEFGJ6CH01D237IXYPQRKLMN89";
const DEFAULT_TIME_OFFSET: i64 = 1;

const DEVICE_PROFILE_URL: &str = "https://fp-it.portal101.cn/deviceprofile/v4";
const SM_ORGANIZATION: &str = "0yD85BjYvGFAvHaSQ1mc";
const SM_APP_ID: &str = "heybox_website";
const SM_PUBLIC_KEY_B64: &str = "MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQCXj9exmI4nQjmT52iwr+yf7hAQ06bfSZHTAHUfRBYiagCf/whhd8es0R79wBigpiHLd28TKA8b8mGR8OiiI1hV+qfynCWihvp3mdj8MiiH6SU3lhro2hkfYzImZB0RmWr2zE4Xt1+A6Oyp6bf+W7JSxYUXHw3nNv7Td4jw4jEFKQIDAQAB";

const DES_RULES: &[(&str, &str, Option<&str>)] = &[
    ("appId", "xx", Some("uy7mzc4h")),
    ("box", "jf", None),
    ("canvas", "yk", Some("snrn887t")),
    ("clientSize", "zx", Some("cpmjjgsu")),
    ("organization", "dp", Some("78moqjfc")),
    ("os", "pj", Some("je6vk6t4")),
    ("platform", "gm", Some("pakxhcd2")),
    ("plugins", "kq", Some("v51m3pzl")),
    ("pmf", "vw", Some("2mdeslu3")),
    ("protocol", "protocol", None),
    ("referer", "ab", Some("y7bmrjlc")),
    ("res", "hf", Some("whxqm2a7")),
    ("rtype", "lo", Some("x8o2h2bl")),
    ("sdkver", "sc", Some("9q3dcxp2")),
    ("status", "an", Some("2jbrxxw4")),
    ("subVersion", "ns", Some("eo3i2puh")),
    ("svm", "qr", Some("fzj3kaeh")),
    ("time", "nb", Some("q2t3odsk")),
    ("timezone", "as", Some("1uv05lj5")),
    ("tn", "py", Some("x9nzj1bp")),
    ("trees", "pi", Some("acfs0xo4")),
    ("ua", "bj", Some("k92crp1t")),
    ("url", "cf", Some("y95hjkoo")),
    ("version", "version", None),
    ("vpw", "ca", Some("r9924ab5")),
];

pub(super) struct HkeyParams {
    pub hkey: String,
    pub time: String,
    pub nonce: String,
}

pub(super) fn sign_hkey(path: &str) -> HkeyParams {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let rand_val: f64 = rand::thread_rng().r#gen();
    let nonce_input = format!("{now}{rand_val}");
    let nonce = md5_hex(nonce_input.as_bytes()).to_ascii_uppercase();
    let hkey = compute_hkey(path, now + DEFAULT_TIME_OFFSET, &nonce);
    HkeyParams {
        hkey,
        time: now.to_string(),
        nonce,
    }
}

// `ov` algorithm with GF(2^8) `InvMixColumns`.
pub(super) fn compute_hkey(path: &str, shifted_time: i64, nonce: &str) -> String {
    let normalized = format!(
        "/{}/",
        path.split('/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("/")
    );
    let t_str = shifted_time.to_string();
    let mapped = [
        map_chars(&t_str, &CHAR_TABLE[..CHAR_TABLE.len() - 2]),
        map_chars(&normalized, CHAR_TABLE),
        map_chars(nonce, CHAR_TABLE),
    ];

    let max_len = mapped.iter().map(String::len).max().unwrap_or(0);
    let mut interleaved = String::with_capacity(20);
    'outer: for idx in 0..max_len {
        for part in &mapped {
            if let Some(&b) = part.as_bytes().get(idx) {
                interleaved.push(b as char);
                if interleaved.len() == 20 {
                    break 'outer;
                }
            }
        }
    }

    let digest = md5_hex(interleaved.as_bytes());
    let tail_bytes: Vec<u8> = digest.as_bytes()[digest.len() - 6..].to_vec();
    let mixed = inv_mix_columns(&tail_bytes);
    let sum: u32 = mixed.into_iter().map(u32::from).sum();
    let suffix = format!("{:02}", sum % 100);
    let prefix = map_chars(&digest[..5], &CHAR_TABLE[..CHAR_TABLE.len() - 4]);
    format!("{prefix}{suffix}")
}

fn map_chars(input: &str, table: &[u8]) -> String {
    let len = table.len();
    input
        .bytes()
        .map(|b| table[(b as usize) % len] as char)
        .collect()
}

fn xtime(e: u8) -> u8 {
    if e & 0x80 != 0 {
        (e << 1) ^ 0x1b
    } else {
        e << 1
    }
}

fn mul3(e: u8) -> u8 {
    xtime(e) ^ e
}

fn mul6(e: u8) -> u8 {
    mul3(xtime(e))
}

fn mul12(e: u8) -> u8 {
    mul6(mul3(xtime(e)))
}

fn mul14(e: u8) -> u8 {
    mul12(e) ^ mul6(e) ^ mul3(e)
}

fn inv_mix_columns(input: &[u8]) -> Vec<u8> {
    let mut e = input.to_vec();
    while e.len() < 4 {
        e.push(0);
    }
    let mut out = vec![
        mul14(e[0]) ^ mul12(e[1]) ^ mul6(e[2]) ^ mul3(e[3]),
        mul3(e[0]) ^ mul14(e[1]) ^ mul12(e[2]) ^ mul6(e[3]),
        mul6(e[0]) ^ mul3(e[1]) ^ mul14(e[2]) ^ mul12(e[3]),
        mul12(e[0]) ^ mul6(e[1]) ^ mul3(e[2]) ^ mul14(e[3]),
    ];
    if e.len() > 4 {
        out.extend_from_slice(&e[4..]);
    }
    out
}

fn md5_hex(bytes: &[u8]) -> String {
    let digest = Md5::digest(bytes);
    let mut hex = String::with_capacity(32);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn des_ecb_obfuscate(plaintext: &str, key8: &str) -> Result<String> {
    let k = key8.as_bytes();
    if k.len() != 8 {
        return Err(Error::UpstreamChanged);
    }
    let mut key24 = [0_u8; 24];
    key24[0..8].copy_from_slice(k);
    key24[8..16].copy_from_slice(k);
    key24[16..24].copy_from_slice(k);
    let cipher = TdesEde3::new_from_slice(&key24).map_err(|_| Error::UpstreamChanged)?;

    let mut data = plaintext.as_bytes().to_vec();
    data.extend_from_slice(&[0_u8; 8]);
    let full_blocks = (data.len() / 8) * 8;
    let mut out = Vec::with_capacity(full_blocks);
    for chunk in data[..full_blocks].as_chunks::<8>().0 {
        let mut block = GenericArray::clone_from_slice(chunk);
        cipher.encrypt_block(&mut block);
        out.extend_from_slice(&block);
    }
    Ok(BASE64.encode(out))
}

fn aes_128_cbc_zero_pad_hex(plaintext: &[u8], key16: &[u8]) -> Result<String> {
    let cipher = Aes128::new_from_slice(key16).map_err(|_| Error::UpstreamChanged)?;
    let mut data = plaintext.to_vec();
    data.push(0_u8);
    while !data.len().is_multiple_of(16) {
        data.push(0_u8);
    }

    let mut prev: [u8; 16] = *b"0102030405060708";
    let mut hex = String::with_capacity(data.len() * 2);
    for chunk in data.as_chunks::<16>().0 {
        let mut block = [0_u8; 16];
        for i in 0..16 {
            block[i] = chunk[i] ^ prev[i];
        }
        let mut aes_block = aes::Block::from(block);
        cipher.encrypt_block(&mut aes_block);
        prev = aes_block.into();
        for b in prev {
            let _ = write!(&mut hex, "{b:02x}");
        }
    }
    Ok(hex)
}

fn compute_tn(map: &BTreeMap<String, Value>) -> String {
    let mut out = String::new();
    for value in map.values() {
        match value {
            Value::Number(num) => {
                if let Some(i) = num.as_i64() {
                    out.push_str(&(i.saturating_mul(10_000)).to_string());
                } else if let Some(f) = num.as_f64() {
                    out.push_str(&(f * 10_000.0).to_string());
                }
            }
            Value::String(s) => out.push_str(s),
            Value::Object(obj) => {
                let nested: BTreeMap<String, Value> =
                    obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                out.push_str(&compute_tn(&nested));
            }
            _ => {}
        }
    }
    out
}

fn generate_smid() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let uid = Uuid::new_v4().to_string();
    let v = format!("{secs}{}00", md5_hex(uid.as_bytes()));
    let smsk = &md5_hex(format!("smsk_web_{v}").as_bytes())[..14];
    format!("{v}{smsk}0")
}

pub(super) async fn fetch_shumei_did(client: &Client) -> Result<String> {
    let uid = Uuid::new_v4().to_string();
    let pri_id = &md5_hex(uid.as_bytes())[..16];

    static SM_PUBLIC_KEY: std::sync::OnceLock<RsaPublicKey> = std::sync::OnceLock::new();
    let pub_key = SM_PUBLIC_KEY.get_or_init(|| {
        let der = BASE64
            .decode(SM_PUBLIC_KEY_B64)
            .expect("constant Shumei public key base64");
        RsaPublicKey::from_public_key_der(&der).expect("constant Shumei RSA public key DER")
    });
    let encrypted_uid = pub_key
        .encrypt(&mut rand::thread_rng(), Pkcs1v15Encrypt, uid.as_bytes())
        .map_err(|_| Error::UpstreamChanged)?;
    let ep = BASE64.encode(encrypted_uid);

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let mut target: BTreeMap<String, Value> = BTreeMap::new();
    target.insert(
        "plugins".into(),
        Value::String(
            "MicrosoftEdgePDFPluginPortableDocumentFormatinternal-pdf-viewer1,MicrosoftEdgePDFViewermhjfbmdgcfjbbpaeojofohoefgiehjai1".into(),
        ),
    );
    target.insert(
        "ua".into(),
        Value::String(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/129.0.0.0 Safari/537.36 Edg/129.0.0.0".into(),
        ),
    );
    target.insert("canvas".into(), Value::String("259ffe69".into()));
    target.insert("timezone".into(), Value::from(-480_i64));
    target.insert("platform".into(), Value::String("Win32".into()));
    target.insert(
        "url".into(),
        Value::String("https://www.xiaoheihe.cn/".into()),
    );
    target.insert("referer".into(), Value::String(String::new()));
    target.insert("res".into(), Value::String("1920_1080_24_1.25".into()));
    target.insert(
        "clientSize".into(),
        Value::String("0_0_1080_1920_1920_1080_1920_1080".into()),
    );
    target.insert("status".into(), Value::String("0011".into()));
    target.insert("vpw".into(), Value::String(Uuid::new_v4().to_string()));
    target.insert("svm".into(), Value::from(now_ms));
    target.insert("trees".into(), Value::String(Uuid::new_v4().to_string()));
    target.insert("pmf".into(), Value::from(now_ms));
    target.insert("protocol".into(), Value::from(102_i64));
    target.insert("organization".into(), Value::String(SM_ORGANIZATION.into()));
    target.insert("appId".into(), Value::String(SM_APP_ID.into()));
    target.insert("os".into(), Value::String("web".into()));
    target.insert("version".into(), Value::String("3.0.0".into()));
    target.insert("sdkver".into(), Value::String("3.0.0".into()));
    target.insert("box".into(), Value::String(String::new()));
    target.insert("rtype".into(), Value::String("all".into()));
    target.insert("smid".into(), Value::String(generate_smid()));
    target.insert("subVersion".into(), Value::String("1.0.0".into()));
    target.insert("time".into(), Value::from(0_i64));

    let tn = md5_hex(compute_tn(&target).as_bytes());
    target.insert("tn".into(), Value::String(tn));

    let mut obfuscated = Map::new();
    for (k, v) in &target {
        if let Some((_, obf_name, des_key)) = DES_RULES.iter().find(|(name, _, _)| *name == k) {
            if let Some(key) = des_key {
                let raw_str = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                obfuscated.insert(
                    (*obf_name).into(),
                    Value::String(des_ecb_obfuscate(&raw_str, key)?),
                );
            } else {
                obfuscated.insert((*obf_name).into(), v.clone());
            }
        } else {
            obfuscated.insert(k.clone(), v.clone());
        }
    }

    let json_bytes =
        serde_json::to_vec(&Value::Object(obfuscated)).map_err(|_| Error::UpstreamChanged)?;
    let mut encoder = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::new(2));
    encoder
        .write_all(&json_bytes)
        .map_err(|_| Error::UpstreamChanged)?;
    let gz_bytes = encoder.finish().map_err(|_| Error::UpstreamChanged)?;
    let gz_b64 = BASE64.encode(gz_bytes);
    let data_hex = aes_128_cbc_zero_pad_hex(gz_b64.as_bytes(), pri_id.as_bytes())?;

    let payload = json!({
        "appId": SM_APP_ID,
        "compress": 2,
        "data": data_hex,
        "encode": 5,
        "ep": ep,
        "organization": SM_ORGANIZATION,
        "os": "web",
    });

    let response = client
        .post(DEVICE_PROFILE_URL)
        .json(&payload)
        .send()
        .await
        .map_err(|error| {
            map_network_error(
                &error,
                crate::i18n::t("platform.xiaoheihe.fp_request_timeout"),
                crate::i18n::t("platform.xiaoheihe.fp_request_failed"),
            )
        })?;
    if !response.status().is_success() {
        return Err(Error::UpstreamChanged);
    }
    let bytes = crate::platforms::util::read_body_limited(response, 256 * 1024, |error| {
        map_network_error(
            error,
            crate::i18n::t("platform.xiaoheihe.fp_read_timeout"),
            crate::i18n::t("platform.xiaoheihe.fp_read_failed"),
        )
    })
    .await?;
    let resp: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
    if resp.get("code").and_then(Value::as_i64) != Some(1100) {
        return Err(Error::UpstreamChanged);
    }
    let device_id = resp
        .pointer("/detail/deviceId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(Error::UpstreamChanged)?;
    Ok(format!("B{device_id}"))
}
