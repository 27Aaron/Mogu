//! Signed Douyin mobile device registration and aweme detail fetch.

use std::{
    future::Future,
    pin::Pin,
    time::{SystemTime, UNIX_EPOCH},
};

use reqwest::{
    Client, Method, StatusCode,
    header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, USER_AGENT},
};
use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;

use crate::{
    Error, Result,
    platforms::util::{map_network_error, read_body_limited},
};

use super::{
    hosts::is_allowed_api_host,
    parse::classify_detail_error,
    sign::{SignedHeaders, encode_query, sign_query, trace_id},
};

const MOBILE_USER_AGENT: &str = "com.ss.android.ugc.aweme/390500 (Linux; U; Android 13; zh_CN; Pixel 6; \
    Build/TQ3A.230805.001; Cronet/TTNetVersion:6b6f6e6e 2024-04-10 \
    QuicVersion:47946d2a 2024-03-28)";
const AID: u32 = 1128;
const LICENSE_ID: u32 = 1_611_921_764;
const GORGON_PROFILES: [u16; 2] = [8404, 4404];
const REGISTER_HOSTS: &[&str] = &["log.snssdk.com", "api.amemv.com"];
const DETAIL_HOSTS: &[&str] = &[
    "api.amemv.com",
    "api3-core-c.amemv.com",
    "aweme.snssdk.com",
    "api5-normal-lf.amemv.com",
    "api3-normal-c.amemv.com",
];
const MAX_JSON_BYTES: usize = 1024 * 1024;
const MAX_REGISTER_ATTEMPTS: usize = 3;
/// Hard cap on signed detail requests for one resolve: every Gorgon profile is
/// tried on every host at most once, whatever the failure.
const MAX_DETAIL_REQUESTS: usize = GORGON_PROFILES.len() * DETAIL_HOSTS.len();

/// A registered or pinned mobile device identity.
///
/// The ids identify (and can get banned) one installation, so none of them may
/// reach [`Debug`](std::fmt::Debug).
#[derive(Clone)]
pub struct MobileDevice {
    pub device_id: String,
    pub iid: String,
    pub cdid: String,
    pub openudid: String,
    /// Set when the device came from `DOUYIN_DEVICE_ID`/`DOUYIN_IID`; such a
    /// device is never replaced by a registration.
    pinned: bool,
}

impl std::fmt::Debug for MobileDevice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MobileDevice")
            .field("device_id", &"<redacted>")
            .field("iid", &"<redacted>")
            .field("cdid", &"<redacted>")
            .field("openudid", &"<redacted>")
            .field("pinned", &self.pinned)
            .finish()
    }
}

impl MobileDevice {
    /// Returns a device pinned by `DOUYIN_DEVICE_ID` and `DOUYIN_IID`.
    ///
    /// Both variables are required; `DOUYIN_CDID` and `DOUYIN_OPENUDID` are
    /// optional and generated when absent.
    pub fn from_env() -> Option<Self> {
        let device_id = first_env(&["DOUYIN_DEVICE_ID"])?;
        let iid = first_env(&["DOUYIN_IID"])?;
        Some(Self {
            device_id,
            iid,
            cdid: first_env(&["DOUYIN_CDID"]).unwrap_or_else(new_cdid),
            openudid: first_env(&["DOUYIN_OPENUDID"]).unwrap_or_else(new_openudid),
            pinned: true,
        })
    }

    fn from_register(payload: &Value, cdid: String, openudid: String) -> Option<Self> {
        let device_id = first_id(payload, &["device_id_str", "device_id"])?;
        let iid = first_id(payload, &["install_id_str", "install_id", "iid"])?;
        Some(Self {
            device_id,
            iid,
            cdid,
            openudid,
            pinned: false,
        })
    }
}

pub async fn fetch_aweme_detail(
    client: &Client,
    device: &mut Option<MobileDevice>,
    aweme_id: &str,
) -> Result<Value> {
    fetch_aweme_detail_with(
        &HttpTransport(client),
        MobileDevice::from_env(),
        device,
        aweme_id,
    )
    .await
}

/// Resolves one aweme with at most one registration sequence and one pass over
/// the (profile, host) pairs. `pinned` is the device fixed by the environment.
///
/// A definitive answer about the video is final at once. Every other failure
/// moves on to the next pair exactly once: one host can refuse a request,
/// answer with a captive-portal page, or change its contract while the others
/// still work, so the sweep does not stop at the first failure, and it never
/// starts over with a fresh random device. A registered device that produced
/// no detail is forgotten so the next resolve registers a new one; a pinned
/// device is never replaced.
async fn fetch_aweme_detail_with(
    transport: &dyn Transport,
    pinned: Option<MobileDevice>,
    device: &mut Option<MobileDevice>,
    aweme_id: &str,
) -> Result<Value> {
    let current = ensure_device(transport, pinned, device).await?;
    let result = request_aweme_detail(transport, &current, aweme_id).await;
    match &result {
        Ok(_) => *device = Some(current),
        Err(_) if current.pinned => {}
        Err(error) if retry_decision(error) == RetryDecision::RetryResetDevice => {
            *device = None;
        }
        Err(_) => {}
    }
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetryDecision {
    /// The upstream gave a definitive answer or its contract changed; another
    /// request cannot help.
    Stop,
    /// A transient failure; try the next host with the same device.
    RetryKeepDevice,
    /// The device looks unusable: finish the remaining hosts, then discard it.
    RetryResetDevice,
}

/// The retry policy of the device registration.
///
/// Registration is one service behind three names, so a changed or refused
/// contract fails the same way on all of them: stop instead of registering
/// another random device against it.
fn retry_decision(error: &Error) -> RetryDecision {
    match error {
        Error::NotFound | Error::RateLimited | Error::LoginRequired => RetryDecision::Stop,
        Error::UpstreamChanged => RetryDecision::Stop,
        Error::Network(_) => RetryDecision::RetryKeepDevice,
        Error::MediaUnavailable => RetryDecision::RetryResetDevice,
        // Unknown errors are not retried.
        _ => RetryDecision::Stop,
    }
}

/// Whether an answer is final for the video itself, so that no other host or
/// profile can change it: the video is missing, the client is throttled, or a
/// login is required.
fn is_definitive(error: &Error) -> bool {
    matches!(
        error,
        Error::NotFound | Error::RateLimited | Error::LoginRequired
    )
}

async fn ensure_device(
    transport: &dyn Transport,
    pinned: Option<MobileDevice>,
    device: &mut Option<MobileDevice>,
) -> Result<MobileDevice> {
    if let Some(existing) = device.clone() {
        return Ok(existing);
    }
    if let Some(pinned) = pinned {
        *device = Some(pinned.clone());
        return Ok(pinned);
    }
    // Registration retries on its own; its failure is final for this resolve.
    let registered = register_device(transport).await?;
    *device = Some(registered.clone());
    Ok(registered)
}

async fn register_device(transport: &dyn Transport) -> Result<MobileDevice> {
    let mut last_error = Error::Network("註冊抖音移動端裝置失敗".into());
    for _ in 0..MAX_REGISTER_ATTEMPTS {
        for host in REGISTER_HOSTS {
            let mut params = common_params();
            append_ephemeral_ids(&mut params);
            let query = encode_query(&params);
            let url = api_url(host, "/service/2/device_register/", &query)?;
            let headers = signed_headers(&params, GORGON_PROFILES[0], true);
            let body = register_payload(&params);
            match transport
                .send_json(Method::POST, url, headers, Some(body))
                .await
            {
                Ok(payload) => {
                    if let Some(device) = MobileDevice::from_register(
                        &payload,
                        param_value(&params, "cdid"),
                        param_value(&params, "openudid"),
                    ) {
                        tracing::debug!(
                            event = "douyin_device_registered",
                            host,
                            "registered Douyin mobile device"
                        );
                        return Ok(device);
                    }
                    // A parseable answer without a device id means the
                    // registration contract changed; more random devices will
                    // not fix it.
                    return Err(Error::UpstreamChanged);
                }
                Err(error) => {
                    last_error = error;
                    if retry_decision(&last_error) == RetryDecision::Stop {
                        return Err(last_error);
                    }
                }
            }
        }
    }
    Err(last_error)
}

async fn request_aweme_detail(
    transport: &dyn Transport,
    device: &MobileDevice,
    aweme_id: &str,
) -> Result<Value> {
    let mut params = common_params();
    params.insert(0, ("aweme_id".into(), aweme_id.to_owned()));
    set_param(&mut params, "is_guest_mode", "0");
    set_param(&mut params, "minor_status", "0");
    append_ephemeral_ids(&mut params);
    set_param(&mut params, "device_id", &device.device_id);
    set_param(&mut params, "iid", &device.iid);
    set_param(&mut params, "cdid", &device.cdid);
    set_param(&mut params, "openudid", &device.openudid);
    let query = encode_query(&params);

    let mut last_error = Error::MediaUnavailable;
    for (version, host) in detail_targets() {
        let url = api_url(host, "/aweme/v1/aweme/detail/", &query)?;
        // Sign per request: the headers carry the signing time, so reusing one
        // signature across hosts sends a stale timestamp to later hosts.
        let headers = signed_headers(&params, version, false);
        match transport.send_json(Method::GET, url, headers, None).await {
            Ok(payload) => {
                if payload.get("aweme_detail").is_some_and(|value| !value.is_null()) {
                    return Ok(payload);
                }
                last_error = classify_detail_error(&payload);
            }
            Err(error) => last_error = error,
        }
        if is_definitive(&last_error) {
            return Err(last_error);
        }
    }
    Err(last_error)
}

/// Every (Gorgon profile, host) pair, capped at [`MAX_DETAIL_REQUESTS`].
fn detail_targets() -> impl Iterator<Item = (u16, &'static str)> {
    GORGON_PROFILES
        .iter()
        .flat_map(|version| DETAIL_HOSTS.iter().map(move |host| (*version, *host)))
        .take(MAX_DETAIL_REQUESTS)
}

/// Boxed reply of one signed request.
type BoxedReply<'a> = Pin<Box<dyn Future<Output = Result<Value>> + Send + 'a>>;

/// Sends one signed mobile request. Production uses HTTP; tests script replies
/// to assert request bounds without touching the network.
trait Transport: Send + Sync {
    fn send_json(
        &self,
        method: Method,
        url: Url,
        headers: HeaderMap,
        body: Option<Vec<u8>>,
    ) -> BoxedReply<'_>;
}

/// Production transport over the resolver's HTTP client.
struct HttpTransport<'a>(&'a Client);

impl Transport for HttpTransport<'_> {
    fn send_json(
        &self,
        method: Method,
        url: Url,
        headers: HeaderMap,
        body: Option<Vec<u8>>,
    ) -> BoxedReply<'_> {
        Box::pin(send_json(self.0, method, url, headers, body))
    }
}

fn signed_headers(params: &[(String, String)], gorgon_version: u16, json_body: bool) -> HeaderMap {
    let query = encode_query(params);
    let signed: SignedHeaders = sign_query(&query, AID, LICENSE_ID, gorgon_version);
    let device_id = param_value(params, "device_id");
    let mut headers = HeaderMap::new();
    insert_header(&mut headers, USER_AGENT, MOBILE_USER_AGENT);
    insert_header(&mut headers, "x-ss-req-ticket", &signed.x_ss_req_ticket);
    insert_header(&mut headers, "x-khronos", &signed.x_khronos);
    insert_header(&mut headers, "x-gorgon", &signed.x_gorgon);
    insert_header(&mut headers, "x-ss-stub", &signed.x_ss_stub);
    insert_header(&mut headers, "x-ladon", &signed.x_ladon);
    insert_header(&mut headers, "x-argus", &signed.x_argus);
    insert_header(&mut headers, "x-tt-trace-id", &trace_id(&device_id));
    insert_header(&mut headers, "sdk-version", "2");
    insert_header(&mut headers, "passport-sdk-version", "203226");
    if json_body {
        insert_header(
            &mut headers,
            CONTENT_TYPE,
            "application/json; charset=utf-8",
        );
    }
    headers
}

fn insert_header(headers: &mut HeaderMap, name: impl TryInto<HeaderName>, value: &str) {
    let Ok(name) = name.try_into() else {
        return;
    };
    if let Ok(value) = HeaderValue::from_str(value) {
        headers.insert(name, value);
    }
}

async fn send_json(
    client: &Client,
    method: Method,
    url: Url,
    headers: HeaderMap,
    body: Option<Vec<u8>>,
) -> Result<Value> {
    let mut request = client.request(method, url).headers(headers);
    if let Some(body) = body {
        request = request.body(body);
    }
    let response = request
        .send()
        .await
        .map_err(|error| map_network_error(&error, "抖音請求逾時", "抖音網路請求失敗"))?;
    map_status(response.status())?;
    let bytes = read_body_limited(response, MAX_JSON_BYTES, |error| {
        map_network_error(error, "抖音請求逾時", "抖音網路請求失敗")
    })
    .await?;
    if bytes.is_empty() {
        return Err(Error::UpstreamChanged);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)
}

/// Maps the statuses with a definitive meaning.
///
/// This API is anonymous and signed, so a 401 or 403 means the request was
/// refused as a whole (its signature or device contract), which another host
/// cannot fix. That is upstream drift: not transient, and not a login the user
/// could renew.
fn map_status(status: StatusCode) -> Result<()> {
    match status {
        StatusCode::TOO_MANY_REQUESTS => Err(Error::RateLimited),
        StatusCode::NOT_FOUND => Err(Error::NotFound),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::UpstreamChanged),
        status if status.is_success() => Ok(()),
        status => Err(Error::Network(format!("抖音介面 HTTP {}", status.as_u16()))),
    }
}

fn api_url(host: &str, path: &str, query: &str) -> Result<Url> {
    if !is_allowed_api_host(host) {
        return Err(Error::Network("抖音介面主機未允許".into()));
    }
    Url::parse(&format!("https://{host}{path}?{query}")).map_err(|_| Error::UpstreamChanged)
}

fn common_params() -> Vec<(String, String)> {
    [
        ("aid", "1128"),
        ("app_name", "aweme"),
        ("version_code", "390500"),
        ("version_name", "39.5.0"),
        ("device_platform", "android"),
        ("os", "android"),
        ("os_version", "13"),
        ("ssmix", "a"),
        ("language", "zh"),
        ("channel", "wandoujia_aweme"),
        ("device_type", "Pixel 6"),
        ("device_brand", "google"),
        ("resolution", "1080*2400"),
        ("dpi", "420"),
        ("host_abi", "arm64-v8a"),
        ("manifest_version_code", "390500"),
        ("update_version_code", "390500"),
        ("ac", "wifi"),
        ("app_type", "normal"),
        ("cpu_support64", "true"),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .collect()
}

fn append_ephemeral_ids(params: &mut Vec<(String, String)>) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    set_param(params, "_rticket", &millis.to_string());
    set_param(params, "cdid", &new_cdid());
    set_param(params, "ts", &now.to_string());
    set_param(params, "iid", &random_decimal_id());
    set_param(params, "device_id", &random_decimal_id());
    set_param(params, "openudid", &new_openudid());
}

fn register_payload(params: &[(String, String)]) -> Vec<u8> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let payload = json!({
        "magic_tag": "ss_app_log",
        "header": {
            // Verbatim upstream device fingerprint: the official app registers
            // with the Simplified Chinese name, so do not translate it.
            "display_name": "抖音",
            "aid": 1128,
            "channel": "wandoujia_aweme",
            "package": "com.ss.android.ugc.aweme",
            "app_version": "39.5.0",
            "version_code": 390500,
            "manifest_version_code": 390500,
            "update_version_code": 390500,
            "sdk_version": "3.9.5",
            "sdk_target_version": 29,
            "os": "Android",
            "os_version": "13",
            "os_api": 33,
            "device_model": "Pixel 6",
            "device_brand": "google",
            "device_manufacturer": "Google",
            "cpu_abi": "arm64-v8a",
            "release_build": "TQ3A.230805.001",
            "density_dpi": 420,
            "display_density": "xhdpi",
            "resolution": "1080x2400",
            "language": "zh",
            "timezone": 8,
            "region": "CN",
            "tz_name": "Asia/Shanghai",
            "cdid": param_value(params, "cdid"),
            "openudid": param_value(params, "openudid"),
            "clientudid": Uuid::new_v4().to_string(),
            "google_aid": "",
            "req_id": Uuid::new_v4().to_string(),
        },
        "_gen_time": now,
    });
    serde_json::to_vec(&payload).unwrap_or_default()
}

fn set_param(params: &mut Vec<(String, String)>, key: &str, value: &str) {
    if let Some(entry) = params.iter_mut().find(|(existing, _)| existing == key) {
        entry.1 = value.to_owned();
    } else {
        params.push((key.to_owned(), value.to_owned()));
    }
}

fn param_value(params: &[(String, String)], key: &str) -> String {
    params
        .iter()
        .find(|(existing, _)| existing == key)
        .map(|(_, value)| value.clone())
        .unwrap_or_default()
}

fn first_env(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        std::env::var(key)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    })
}

fn first_id(payload: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        payload.get(*key).and_then(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .or_else(|| value.as_u64().map(|number| number.to_string()))
                .or_else(|| value.as_i64().map(|number| number.to_string()))
                .filter(|id| !id.is_empty() && id != "0")
        })
    })
}

fn new_cdid() -> String {
    Uuid::new_v4().to_string()
}

fn new_openudid() -> String {
    hex_of(&Uuid::new_v4().as_bytes()[..8])
}

fn random_decimal_id() -> String {
    let bytes = Uuid::new_v4();
    let value = u128::from_be_bytes(*bytes.as_bytes()) % 10u128.pow(19);
    value.max(1).to_string()
}

fn hex_of(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::{collections::HashSet, future::ready, sync::Mutex};

    use serde_json::json;

    use super::*;

    const AWEME_ID: &str = "7661946724177829115";
    const REGISTERED_DEVICE_ID: &str = "6001234567890";
    const PINNED_DEVICE_ID: &str = "6009876543210";

    #[test]
    fn definitive_errors_stop_retrying() {
        for error in [Error::NotFound, Error::RateLimited, Error::LoginRequired] {
            assert_eq!(retry_decision(&error), RetryDecision::Stop);
        }
    }

    #[test]
    fn transient_network_errors_keep_the_device() {
        assert_eq!(
            retry_decision(&Error::Network("timeout".into())),
            RetryDecision::RetryKeepDevice
        );
    }

    #[test]
    fn upstream_drift_is_terminal_but_empty_details_reset_the_device() {
        assert_eq!(retry_decision(&Error::UpstreamChanged), RetryDecision::Stop);
        assert_eq!(
            retry_decision(&Error::MediaUnavailable),
            RetryDecision::RetryResetDevice
        );
        assert_eq!(
            retry_decision(&Error::Config(String::new())),
            RetryDecision::Stop
        );
    }

    #[test]
    fn refused_requests_are_reported_as_upstream_drift() {
        for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
            assert!(
                matches!(map_status(status), Err(Error::UpstreamChanged)),
                "{status}"
            );
        }
        assert!(matches!(
            map_status(StatusCode::TOO_MANY_REQUESTS),
            Err(Error::RateLimited)
        ));
        assert!(matches!(
            map_status(StatusCode::NOT_FOUND),
            Err(Error::NotFound)
        ));
        assert!(matches!(map_status(StatusCode::OK), Ok(())));
        // Server-side failures stay transient so the remaining hosts are tried.
        assert!(matches!(
            map_status(StatusCode::INTERNAL_SERVER_ERROR),
            Err(Error::Network(_))
        ));
    }

    #[test]
    fn device_debug_redacts_every_identifier() {
        let device = MobileDevice {
            device_id: REGISTERED_DEVICE_ID.into(),
            iid: "7001234567890".into(),
            cdid: "3f6c1a2e9d4b4c5e8a7f1b2c3d4e5f60".into(),
            openudid: "9f8e7d6c5b4a3921".into(),
            pinned: false,
        };
        let debug = format!("{:?}", device.clone());
        assert!(debug.contains("<redacted>"));
        for value in [
            &device.device_id,
            &device.iid,
            &device.cdid,
            &device.openudid,
        ] {
            assert!(
                !debug.contains(value.as_str()),
                "leaked a device identifier"
            );
        }
    }

    /// One signed request the code under test sent. Holds a device id and a
    /// signature, so it gets no `Debug`.
    #[derive(Clone)]
    struct Sent {
        registration: bool,
        device_id: String,
        ladon: String,
    }

    /// Scripts one reply per request kind and records everything sent.
    struct Scripted {
        registration: fn(usize) -> Result<Value>,
        detail: fn(usize) -> Result<Value>,
        sent: Mutex<Vec<Sent>>,
    }

    impl Scripted {
        fn new(
            registration: fn(usize) -> Result<Value>,
            detail: fn(usize) -> Result<Value>,
        ) -> Self {
            Self {
                registration,
                detail,
                sent: Mutex::new(Vec::new()),
            }
        }

        fn of_kind(&self, registration: bool) -> Vec<Sent> {
            self.sent
                .lock()
                .unwrap()
                .iter()
                .filter(|sent| sent.registration == registration)
                .cloned()
                .collect()
        }

        fn registrations_total(&self) -> usize {
            registration_count(&self.sent.lock().unwrap())
        }

        fn details(&self) -> Vec<Sent> {
            self.of_kind(false)
        }

        /// Asserts the resolve stayed inside its request budget.
        fn assert_within_budget(&self) {
            assert!(
                self.registrations_total() <= MAX_REGISTER_ATTEMPTS * REGISTER_HOSTS.len(),
                "too many registration requests"
            );
            assert!(
                self.details().len() <= MAX_DETAIL_REQUESTS,
                "too many detail requests"
            );
        }
    }

    impl Transport for Scripted {
        fn send_json(
            &self,
            method: Method,
            url: Url,
            headers: HeaderMap,
            _body: Option<Vec<u8>>,
        ) -> BoxedReply<'_> {
            let registration = method == Method::POST;
            let device_id = url
                .query_pairs()
                .find(|(key, _)| key == "device_id")
                .map_or_else(String::new, |(_, value)| value.into_owned());
            let ladon = headers
                .get("x-ladon")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            let mut sent = self.sent.lock().unwrap();
            let reply = if registration {
                (self.registration)(registration_count(&sent))
            } else {
                (self.detail)(sent.iter().filter(|sent| !sent.registration).count())
            };
            sent.push(Sent {
                registration,
                device_id,
                ladon,
            });
            drop(sent);
            Box::pin(ready(reply))
        }
    }

    fn registration_count(sent: &[Sent]) -> usize {
        sent.iter().filter(|sent| sent.registration).count()
    }

    fn registered(_: usize) -> Result<Value> {
        Ok(json!({
            "device_id_str": REGISTERED_DEVICE_ID,
            "install_id_str": "7001234567890"
        }))
    }

    fn aweme(_: usize) -> Result<Value> {
        Ok(json!({"status_code": 0, "aweme_detail": {"aweme_id": AWEME_ID}}))
    }

    /// An unparseable or empty body.
    fn unparseable(_: usize) -> Result<Value> {
        Err(Error::UpstreamChanged)
    }

    /// A parseable body whose shape is not understood.
    fn unknown_body(_: usize) -> Result<Value> {
        Ok(json!({"status_code": 7}))
    }

    /// The HTTP status mapping for a refused request.
    fn refused(_: usize) -> Result<Value> {
        map_status(StatusCode::FORBIDDEN).map(|()| Value::Null)
    }

    fn offline(_: usize) -> Result<Value> {
        Err(Error::Network("抖音網路請求失敗".into()))
    }

    /// A well-formed answer that simply carries no aweme.
    fn no_detail(_: usize) -> Result<Value> {
        Ok(json!({"status_code": 0}))
    }

    fn pinned_device() -> MobileDevice {
        MobileDevice {
            device_id: PINNED_DEVICE_ID.into(),
            iid: "7009876543210".into(),
            cdid: "pinned-cdid".into(),
            openudid: "pinned-openudid".into(),
            pinned: true,
        }
    }

    fn detail_device_ids(sent: &[Sent]) -> Vec<&str> {
        sent.iter().map(|sent| sent.device_id.as_str()).collect()
    }

    #[tokio::test]
    async fn drift_and_refused_requests_sweep_every_target_once_without_a_new_device() {
        // An unparseable body, an unknown body, and a refused request may come
        // from a single host, so every (profile, host) pair is tried exactly
        // once with the same device. What must not happen is a second device
        // registration or a second sweep.
        for detail in [
            unparseable as fn(usize) -> Result<Value>,
            unknown_body,
            refused,
        ] {
            let transport = Scripted::new(registered, detail);
            let mut device = None;

            let error = fetch_aweme_detail_with(&transport, None, &mut device, AWEME_ID)
                .await
                .expect_err("drift must fail");

            assert!(matches!(error, Error::UpstreamChanged));
            assert_eq!(
                transport.registrations_total(),
                1,
                "re-registered a device on drift"
            );
            let details = transport.details();
            assert_eq!(details.len(), MAX_DETAIL_REQUESTS);
            assert_eq!(
                detail_device_ids(&details),
                vec![REGISTERED_DEVICE_ID; MAX_DETAIL_REQUESTS]
            );
            transport.assert_within_budget();
            // Drift says nothing about the device, so it is kept for next time.
            assert!(device.is_some_and(|device| !device.pinned));
        }
    }

    #[tokio::test]
    async fn one_anomalous_host_does_not_fail_the_resolve() {
        // The first two targets answer with junk; the third carries the aweme.
        let flaky = |index: usize| match index {
            0 => Err(Error::UpstreamChanged),
            1 => map_status(StatusCode::FORBIDDEN).map(|()| Value::Null),
            _ => aweme(index),
        };
        let transport = Scripted::new(registered, flaky);
        let mut device = None;

        let payload = fetch_aweme_detail_with(&transport, None, &mut device, AWEME_ID)
            .await
            .expect("a healthy host answers");

        assert_eq!(
            payload
                .pointer("/aweme_detail/aweme_id")
                .and_then(Value::as_str),
            Some(AWEME_ID)
        );
        assert_eq!(transport.registrations_total(), 1);
        assert_eq!(transport.details().len(), 3);
        assert!(
            device.is_some_and(|device| device.device_id == REGISTERED_DEVICE_ID),
            "the working device was discarded"
        );
    }

    #[tokio::test]
    async fn a_definitive_answer_stops_the_sweep_at_once() {
        // "作品不存在" is a verbatim upstream status message; do not translate it.
        let missing = |_: usize| Ok(json!({"status_code": 0, "status_msg": "作品不存在"}));
        let transport = Scripted::new(registered, missing);
        let mut device = None;

        let error = fetch_aweme_detail_with(&transport, None, &mut device, AWEME_ID)
            .await
            .expect_err("a missing video must fail");

        assert!(matches!(error, Error::NotFound));
        assert_eq!(
            transport.details().len(),
            1,
            "a definitive answer was asked again"
        );
        // A missing video says nothing about the device, so it is kept.
        assert!(device.is_some_and(|device| !device.pinned));
    }

    #[tokio::test]
    async fn network_failures_try_each_target_once() {
        let transport = Scripted::new(registered, offline);
        let mut device = None;

        let error = fetch_aweme_detail_with(&transport, None, &mut device, AWEME_ID)
            .await
            .expect_err("an offline upstream must fail");

        assert!(matches!(error, Error::Network(_)));
        assert_eq!(transport.registrations_total(), 1);
        let details = transport.details();
        assert_eq!(details.len(), MAX_DETAIL_REQUESTS);
        assert_eq!(
            detail_device_ids(&details),
            vec![REGISTERED_DEVICE_ID; MAX_DETAIL_REQUESTS]
        );
        transport.assert_within_budget();
    }

    #[tokio::test]
    async fn registration_network_failures_are_bounded() {
        let transport = Scripted::new(offline, aweme);
        let mut device = None;

        let error = fetch_aweme_detail_with(&transport, None, &mut device, AWEME_ID)
            .await
            .expect_err("a failed registration must fail");

        assert!(matches!(error, Error::Network(_)));
        assert_eq!(
            transport.registrations_total(),
            MAX_REGISTER_ATTEMPTS * REGISTER_HOSTS.len()
        );
        assert!(transport.details().is_empty());
        assert!(device.is_none());
    }

    #[tokio::test]
    async fn registration_drift_is_terminal() {
        // A parseable answer without a device id: more random devices cannot help.
        let unexpected = |_: usize| Ok(json!({"message": "unexpected"}));
        let transport = Scripted::new(unexpected, aweme);
        let mut device = None;

        let error = fetch_aweme_detail_with(&transport, None, &mut device, AWEME_ID)
            .await
            .expect_err("registration drift must fail");

        assert!(matches!(error, Error::UpstreamChanged));
        assert_eq!(transport.registrations_total(), 1);
        assert!(transport.details().is_empty());
    }

    #[derive(Clone, Copy)]
    enum Expected {
        Drift,
        Missing,
        Offline,
    }

    impl Expected {
        fn check(self, error: &Error) {
            match self {
                Self::Drift => assert!(matches!(error, Error::UpstreamChanged)),
                Self::Missing => assert!(matches!(error, Error::MediaUnavailable)),
                Self::Offline => assert!(matches!(error, Error::Network(_))),
            }
        }
    }

    #[tokio::test]
    async fn pinned_devices_are_never_replaced_or_reswept() {
        // (reply, expected error, expected detail requests). Every failure
        // sweeps each target at most once with the same pinned ids, and never
        // registers another device.
        for (detail, expected, expected_details) in [
            (
                unparseable as fn(usize) -> Result<Value>,
                Expected::Drift,
                MAX_DETAIL_REQUESTS,
            ),
            (no_detail, Expected::Missing, MAX_DETAIL_REQUESTS),
            (offline, Expected::Offline, MAX_DETAIL_REQUESTS),
        ] {
            // Registration would fail: a pinned device must keep it untouched.
            let transport = Scripted::new(offline, detail);
            let mut device = None;

            let error =
                fetch_aweme_detail_with(&transport, Some(pinned_device()), &mut device, AWEME_ID)
                    .await
                    .expect_err("a failing detail sweep must fail");

            expected.check(&error);
            assert_eq!(
                transport.registrations_total(),
                0,
                "pinned device re-registered"
            );
            let details = transport.details();
            assert_eq!(
                details.len(),
                expected_details,
                "pinned ids were re-swept after a definitive failure"
            );
            assert!(
                detail_device_ids(&details)
                    .iter()
                    .all(|device_id| *device_id == PINNED_DEVICE_ID),
                "a pinned device was swapped out mid-sweep"
            );
            transport.assert_within_budget();
            assert!(
                device.is_some_and(|device| device.pinned),
                "a pinned device was discarded"
            );
        }
    }

    #[tokio::test]
    async fn devices_that_return_no_detail_are_forgotten_but_kept_on_network_errors() {
        let transport = Scripted::new(registered, no_detail);
        let mut device = None;

        let error = fetch_aweme_detail_with(&transport, None, &mut device, AWEME_ID)
            .await
            .expect_err("a missing aweme must fail");

        assert!(matches!(error, Error::MediaUnavailable));
        assert_eq!(transport.details().len(), MAX_DETAIL_REQUESTS);
        assert!(
            device.is_none(),
            "a registered device without detail must be forgotten"
        );

        let transport = Scripted::new(registered, offline);
        let mut device = None;
        let _ = fetch_aweme_detail_with(&transport, None, &mut device, AWEME_ID).await;
        assert!(
            device.is_some_and(|device| device.device_id == REGISTERED_DEVICE_ID),
            "a network failure says nothing about the device"
        );
    }

    #[tokio::test]
    async fn successful_detail_keeps_the_registered_device() {
        let transport = Scripted::new(registered, aweme);
        let mut device = None;

        let payload = fetch_aweme_detail_with(&transport, None, &mut device, AWEME_ID)
            .await
            .expect("detail");

        assert_eq!(
            payload
                .pointer("/aweme_detail/aweme_id")
                .and_then(Value::as_str),
            Some(AWEME_ID)
        );
        assert_eq!(transport.registrations_total(), 1);
        assert_eq!(transport.details().len(), 1);
        assert!(device.is_some_and(|device| !device.pinned));
    }

    #[tokio::test]
    async fn detail_requests_are_signed_per_request() {
        let transport = Scripted::new(registered, offline);
        let mut device = None;
        let _ = fetch_aweme_detail_with(&transport, None, &mut device, AWEME_ID).await;

        // Every signature embeds random bytes, so a fresh one is never a copy
        // of the previous request's.
        let ladons = transport.details();
        assert_eq!(ladons.len(), MAX_DETAIL_REQUESTS);
        let distinct = ladons
            .iter()
            .map(|sent| sent.ladon.as_str())
            .collect::<HashSet<_>>();
        assert_eq!(
            distinct.len(),
            MAX_DETAIL_REQUESTS,
            "signatures were reused"
        );
    }

    #[tokio::test]
    async fn null_aweme_detail_sweeps_every_target_and_resets_device() {
        let transport = Scripted::new(registered, |_| {
            Ok(json!({"status_code": 0, "aweme_detail": null}))
        });
        let mut device = None;

        let error = fetch_aweme_detail_with(&transport, None, &mut device, AWEME_ID)
            .await
            .expect_err("null aweme_detail must fail");

        assert!(matches!(error, Error::MediaUnavailable));
        assert_eq!(transport.details().len(), MAX_DETAIL_REQUESTS);
        assert!(device.is_none());
    }

    #[test]
    fn detail_errors_are_classified_from_status_messages() {
        assert!(matches!(
            classify_detail_error(&json!({"status_msg": "作品不存在"})),
            Error::NotFound
        ));
        assert!(matches!(
            classify_detail_error(&json!({"status_msg": "已删除"})),
            Error::NotFound
        ));
        assert!(matches!(
            classify_detail_error(&json!({"status_code": 0})),
            Error::MediaUnavailable
        ));
        assert!(matches!(
            classify_detail_error(&json!({"status_code": 1})),
            Error::UpstreamChanged
        ));
    }
}
