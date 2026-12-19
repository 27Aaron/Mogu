//! SSRF protection through host allowlists, DNS pinning, and public-IP checks.

use std::{
    collections::HashSet,
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    time::Duration,
};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use tokio::time::timeout;
use url::{Host, Url};

use crate::{Error, Result};

use crate::media::host::host_matches_rules;

pub(super) const DNS_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn validate_media_url<'a>(
    url: &'a Url,
    allowed_hosts: &HashSet<String>,
) -> Result<&'a str> {
    if url.scheme() != "https" {
        return Err(Error::Download(
            crate::i18n::t("media.dl.ssrf_https_required").to_owned(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::Download(
            crate::i18n::t("media.dl.ssrf_userinfo").to_owned(),
        ));
    }
    // Reviewed CDN hosts may use non-default HTTPS ports.
    if url.fragment().is_some() {
        return Err(Error::Download(
            crate::i18n::t("media.dl.ssrf_fragment").to_owned(),
        ));
    }
    if url.port() == Some(0) {
        return Err(Error::Download(
            crate::i18n::t("media.dl.ssrf_invalid_port").to_owned(),
        ));
    }

    let host = match url.host() {
        Some(Host::Domain(host)) if !host.ends_with('.') => host,
        _ => {
            return Err(Error::Download(
                crate::i18n::t("media.dl.ssrf_invalid_host").to_owned(),
            ));
        }
    };
    let normalized = host.to_ascii_lowercase();
    if !host_is_allowed(&normalized, allowed_hosts) {
        return Err(Error::Download(
            crate::i18n::t("media.dl.ssrf_host_not_allowed").to_owned(),
        ));
    }

    Ok(host)
}

pub(super) fn host_is_allowed(host: &str, allowed_hosts: &HashSet<String>) -> bool {
    host_matches_rules(host, allowed_hosts.iter().map(String::as_str))
}

/// Carries a typed SSRF/DNS error through `reqwest::dns::Resolve` so callers
/// can distinguish blocked private IPs and DNS timeouts from generic failures.
#[derive(Debug)]
pub(super) struct SsrfDnsError {
    pub(super) kind: SsrfDnsErrorKind,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum SsrfDnsErrorKind {
    DisallowedIp,
    Timeout,
    NoAddr,
    Failed,
}

impl SsrfDnsErrorKind {
    pub(super) fn into_error(self) -> Error {
        match self {
            Self::DisallowedIp => {
                Error::Download(crate::i18n::t("media.dl.ssrf_disallowed_ip").to_owned())
            }
            Self::Timeout => Error::Network(crate::i18n::t("media.dl.dns_timeout").to_owned()),
            Self::NoAddr => Error::Network(crate::i18n::t("media.dl.dns_no_addr").to_owned()),
            Self::Failed => Error::Network(crate::i18n::t("media.dl.dns_failed").to_owned()),
        }
    }
}

impl fmt::Display for SsrfDnsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SSRF/DNS resolution rejected")
    }
}

impl std::error::Error for SsrfDnsError {}

/// Pooled `reqwest` DNS resolver that enforces [`DNS_TIMEOUT`] and rejects any
/// private, loopback, link-local, or reserved IP address at connect time.
#[derive(Debug, Clone, Default)]
pub(super) struct PublicDnsResolver {
    /// When configured with a proxy, allow resolving the proxy's own hostname
    /// (e.g. `localhost`) while still filtering every target host resolved locally.
    exempt_proxy_host: Option<String>,
}

impl PublicDnsResolver {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn with_proxy_exempt(proxy: &Url) -> Self {
        Self {
            exempt_proxy_host: proxy.host_str().map(str::to_ascii_lowercase),
        }
    }
}

impl Resolve for PublicDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let exempt = self
            .exempt_proxy_host
            .as_deref()
            .is_some_and(|proxy_host| host.eq_ignore_ascii_case(proxy_host));
        Box::pin(async move {
            let addresses = timeout(DNS_TIMEOUT, tokio::net::lookup_host((host.as_str(), 0)))
                .await
                .map_err(|_| -> Box<dyn std::error::Error + Send + Sync> {
                    Box::new(SsrfDnsError {
                        kind: SsrfDnsErrorKind::Timeout,
                    })
                })?
                .map_err(|_| -> Box<dyn std::error::Error + Send + Sync> {
                    Box::new(SsrfDnsError {
                        kind: SsrfDnsErrorKind::Failed,
                    })
                })?
                .collect::<Vec<_>>();
            if addresses.is_empty() {
                return Err(Box::new(SsrfDnsError {
                    kind: SsrfDnsErrorKind::NoAddr,
                })
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            if !exempt && addresses.iter().any(|addr| is_forbidden_ip(addr.ip())) {
                return Err(Box::new(SsrfDnsError {
                    kind: SsrfDnsErrorKind::DisallowedIp,
                })
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            let iter: Addrs = Box::new(addresses.into_iter());
            Ok(iter)
        })
    }
}

pub(super) fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_forbidden_ipv4(ip),
        IpAddr::V6(ip) => is_forbidden_ipv6(ip),
    }
}

pub(super) fn is_forbidden_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _d] = ip.octets();

    a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b)) // Shared address space (RFC 6598).
        || (a == 169 && b == 254) // Link-local; includes cloud metadata endpoints.
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2) // Documentation (TEST-NET-1).
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (b == 18 || b == 19)) // Benchmarking.
        || (a == 198 && b == 51 && c == 100) // Documentation (TEST-NET-2).
        || (a == 203 && b == 0 && c == 113) // Documentation (TEST-NET-3).
        || a >= 224 // Multicast, reserved, or limited broadcast.
}

pub(super) fn is_forbidden_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_forbidden_ipv4(mapped);
    }

    let segments = ip.segments();
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || segments[..6] == [0; 6] // Deprecated IPv4-compatible address space (::/96).
        || (segments[0] & 0xfe00) == 0xfc00 // Unique-local addresses.
        || (segments[0] & 0xffc0) == 0xfe80 // Link-local addresses.
        || (segments[0] & 0xffc0) == 0xfec0 // Deprecated site-local addresses.
        || (segments[0] == 0x0064
            && segments[1] == 0xff9b
            && (segments[2..6] == [0; 4] || segments[2] == 1)) // NAT64 prefixes.
        || (segments[0] == 0x0100 && segments[1] == 0 && segments[2] == 0 && segments[3] == 0) // Discard-only.
        || segments[0] == 0x2002 // 6to4.
        || (segments[0] == 0x2001 && segments[1] == 0) // Teredo.
        || (segments[0] == 0x2001 && segments[1] == 2) // Benchmarking.
        || (segments[0] == 0x2001 && (segments[1] & 0xfff0) == 0x0010) // ORCHID.
        || (segments[0] == 0x2001 && (segments[1] & 0xfff0) == 0x0020) // ORCHIDv2.
        || (segments[0] == 0x2001 && segments[1] == 0x0db8) // Documentation.
        || (segments[0] == 0x3fff && (segments[1] & 0xf000) == 0) // Documentation (3fff::/20).
        || segments[0] == 0x5f00 // Segment-routing SIDs.
}

pub(super) fn valid_host_name(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

pub(super) fn valid_allowlist_entry(entry: &str) -> bool {
    if let Some(suffix) = entry.strip_prefix('.') {
        valid_host_name(suffix) && suffix.contains('.')
    } else {
        valid_host_name(entry)
    }
}

pub(super) fn normalize_allowed_hosts(
    hosts: impl IntoIterator<Item = impl AsRef<str>>,
) -> Result<HashSet<String>> {
    let allowed_hosts = hosts
        .into_iter()
        .map(|host| host.as_ref().trim().to_ascii_lowercase())
        .filter(|host| !host.is_empty())
        .collect::<HashSet<_>>();
    if allowed_hosts.is_empty()
        || allowed_hosts
            .iter()
            .any(|host| !valid_allowlist_entry(host))
    {
        return Err(Error::Config(
            crate::i18n::t("media.dl.ssrf_allowlist_invalid").to_owned(),
        ));
    }
    Ok(allowed_hosts)
}
