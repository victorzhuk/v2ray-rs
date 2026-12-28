use std::borrow::Cow;
use std::error::Error as StdError;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::alphabet::{STANDARD as STANDARD_ALPHABET, URL_SAFE as URL_SAFE_ALPHABET};
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use futures::StreamExt;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use thiserror::Error;

const TOLERANT_CONFIG: GeneralPurposeConfig =
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent);
const STANDARD_TOLERANT: GeneralPurpose = GeneralPurpose::new(&STANDARD_ALPHABET, TOLERANT_CONFIG);
const URL_SAFE_TOLERANT: GeneralPurpose = GeneralPurpose::new(&URL_SAFE_ALPHABET, TOLERANT_CONFIG);

pub(crate) fn decode_base64_tolerant(input: &str) -> Result<Vec<u8>, base64::DecodeError> {
    let cleaned: Cow<'_, str> = if input.bytes().any(|b| b.is_ascii_whitespace()) {
        Cow::Owned(
            input
                .chars()
                .filter(|c| !c.is_ascii_whitespace())
                .collect::<String>(),
        )
    } else {
        Cow::Borrowed(input)
    };
    STANDARD_TOLERANT
        .decode(cleaned.as_bytes())
        .or_else(|_| URL_SAFE_TOLERANT.decode(cleaned.as_bytes()))
}

pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const USER_AGENT: &str = concat!("v2ray-rs/", env!("CARGO_PKG_VERSION"));
pub(crate) const REDIRECT_CAP: usize = 10;

/// Decides whether one redirect hop may be followed. Refuses a scheme
/// downgrade from `https` to `http`, refuses any non-HTTP(S) scheme, private or
/// local redirect targets, and enforces the hop cap.
pub(crate) fn redirect_allowed(
    scheme_from: Option<&str>,
    next: &reqwest::Url,
    hops: usize,
    cap: usize,
) -> bool {
    if hops >= cap || !target_is_public(next) {
        return false;
    }
    match next.scheme() {
        "https" => true,
        "http" => !matches!(scheme_from, Some("https")),
        _ => false,
    }
}

/// Shared public-target policy for redirect hops, initial subscription URLs,
/// and UI validation. DNS names are not resolved here; public names stay
/// allowed and private literals cannot masquerade as one.
fn target_is_public(url: &reqwest::Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    !host_is_private_or_local(host)
}

/// Static host policy shared by URL validation and subscription import. No DNS
/// lookup happens: only literals, numeric forms that normalize to an IPv4
/// address, and local host names are classified.
pub(crate) fn host_is_private_or_local(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    // A trailing root dot names the same host (`localhost.` == `localhost`):
    // strip exactly one before literal parsing.
    let literal = host.strip_suffix('.').unwrap_or(host);
    if let Ok(ip) = literal.parse::<std::net::IpAddr>() {
        return ip_is_private_or_local(ip);
    }
    if let Some(ip) = parse_numeric_ipv4(literal) {
        return ip_is_private_or_local(std::net::IpAddr::V4(ip));
    }
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(
        name.as_str(),
        "localhost" | "localdomain" | "ip6-localhost" | "ip6-loopback"
    ) || name.ends_with(".localhost")
        || name.ends_with(".localdomain")
        || name.ends_with(".ip6-localhost")
        || name.ends_with(".ip6-loopback")
}

/// Parses inet_aton-style numeric IPv4 hosts (decimal, octal, hex, and short
/// forms such as `127.1`) so noncanonical spellings cannot bypass the literal
/// check.
fn parse_numeric_ipv4(host: &str) -> Option<std::net::Ipv4Addr> {
    let host = host.strip_suffix('.').unwrap_or(host);
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let nums: Vec<u64> = parts
        .iter()
        .map(|part| parse_ipv4_part(part))
        .collect::<Option<_>>()?;
    let value = match nums.as_slice() {
        [n] => *n,
        [a, b] if *a <= 0xff && *b <= 0xff_ffff => (a << 24) | b,
        [a, b, c] if *a <= 0xff && *b <= 0xff && *c <= 0xffff => (a << 24) | (b << 16) | c,
        [a, b, c, d] if [a, b, c, d].iter().all(|&&n| n <= 0xff) => {
            (a << 24) | (b << 16) | (c << 8) | d
        }
        _ => return None,
    };
    if value > u64::from(u32::MAX) {
        return None;
    }
    let value = value as u32;
    Some(std::net::Ipv4Addr::new(
        (value >> 24) as u8,
        (value >> 16) as u8,
        (value >> 8) as u8,
        value as u8,
    ))
}

fn parse_ipv4_part(part: &str) -> Option<u64> {
    if part.is_empty() {
        return None;
    }
    let (digits, radix) =
        if let Some(rest) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            if rest.is_empty() {
                return Some(0);
            }
            (rest, 16)
        } else if part.len() > 1 && part.starts_with('0') {
            (&part[1..], 8)
        } else {
            (part, 10)
        };
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    u64::from_str_radix(digits, radix).ok()
}

/// The one public subscription-URL predicate shared by the fetch path and the
/// UI forms: an `http`/`https` URL whose host is a public literal or a
/// non-localhost name. Any other input — unparsable text, foreign scheme,
/// private literal — is rejected, so classification logic cannot drift between
/// fetch-time enforcement and form-time feedback.
pub fn subscription_url_is_public(url: &str) -> bool {
    let parsed = match reqwest::Url::parse(url) {
        Ok(parsed) => parsed,
        Err(_) => return false,
    };
    matches!(parsed.scheme(), "http" | "https") && target_is_public(&parsed)
}

/// Carried through the resolver error chain so `fetch_with_client` can
/// classify a DNS-answer refusal as a non-transient `FetchError::InvalidUrl`
/// instead of a retryable network error.
#[derive(Debug)]
struct PrivateTargetRejected {
    host: String,
}

impl std::fmt::Display for PrivateTargetRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "host {} resolves to a private or local address",
            self.host
        )
    }
}

impl std::error::Error for PrivateTargetRejected {}

fn private_target_rejection_host(err: &reqwest::Error) -> Option<String> {
    let mut source = err.source();
    while let Some(err) = source {
        if let Some(rejected) = err.downcast_ref::<PrivateTargetRejected>() {
            return Some(rejected.host.clone());
        }
        source = err.source();
    }
    None
}

/// OS-backed lookup passed to [`PublicTargetsResolver`] in production.
struct TokioLookup;

impl Resolve for TokioLookup {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let host = name.as_str().to_owned();
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0u16))
                .await?
                .collect();
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// Connector-level resolver refusing every answer that contains a private or
/// local address. Wired into the production subscription client so a
/// rebinding DNS answer cannot redirect a connect, including on redirect
/// hops where only the URL string was validated. A single private answer
/// rejects the whole lookup: partial filtering would let an attacker mix
/// public answers with the private one they want reached.
pub(crate) struct PublicTargetsResolver {
    inner: Arc<dyn Resolve>,
}

impl Default for PublicTargetsResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl PublicTargetsResolver {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(TokioLookup),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_inner(inner: Arc<dyn Resolve>) -> Self {
        Self { inner }
    }
}

impl Resolve for PublicTargetsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let inner = self.inner.clone();
        Box::pin(async move {
            let host = name.as_str().to_owned();
            let addrs: Vec<SocketAddr> = inner.resolve(name).await?.collect();
            if addrs.iter().any(|addr| ip_is_private_or_local(addr.ip())) {
                return Err(Box::new(PrivateTargetRejected { host })
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

fn embedded_ipv4(hi: u16, lo: u16) -> std::net::Ipv4Addr {
    std::net::Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8)
}

pub(crate) fn ip_is_private_or_local(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let octets = v4.octets();
            let is_cgnat = octets[0] == 100 && (octets[1] & 0xc0) == 64;
            let is_ietf_protocol = octets[0] == 192 && octets[1] == 0 && octets[2] == 0;
            let is_benchmarking = octets[0] == 198 && (octets[1] & 0xfe) == 18;
            let is_this_network = octets[0] == 0;
            let is_multicast = octets[0] & 0xf0 == 224;
            let is_reserved = octets[0] >= 240;
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || is_cgnat
                || is_ietf_protocol
                || is_benchmarking
                || is_this_network
                || is_multicast
                || is_reserved
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_is_private_or_local(std::net::IpAddr::V4(v4));
            }
            let segments = v6.segments();
            // IPv4-compatible (::/96) and IPv4-translated (::ffff:0:0:0/96)
            // prefixes are not globally routable public unicast space.
            if segments[..6] == [0, 0, 0, 0, 0, 0] || segments[..6] == [0, 0, 0, 0, 0xffff, 0] {
                return true;
            }
            // Discard-only (100::/64), Teredo (2001::/32), and benchmarking (2001:2::/48).
            if segments[..4] == [0x0100, 0, 0, 0]
                || (segments[0] == 0x2001 && segments[1] == 0x0000)
                || segments[..3] == [0x2001, 0x0002, 0]
            {
                return true;
            }
            // Local-use NAT64 prefix (RFC 8215).
            if segments[..3] == [0x0064, 0xff9b, 0x0001] {
                return true;
            }
            // Well-known NAT64 (64:ff9b::/96) embeds an IPv4 address.
            if segments[..6] == [0x0064, 0xff9b, 0, 0, 0, 0] {
                let v4 = embedded_ipv4(segments[6], segments[7]);
                return ip_is_private_or_local(std::net::IpAddr::V4(v4));
            }
            // 6to4 (2002::/16) embeds an IPv4 address in segments 1 and 2.
            if segments[0] == 0x2002 {
                let v4 = embedded_ipv4(segments[1], segments[2]);
                if ip_is_private_or_local(std::net::IpAddr::V4(v4)) {
                    return true;
                }
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unicast_link_local()
                || (segments[0] & 0xfe00) == 0xfc00
                || (segments[0] & 0xffc0) == 0xfec0
                || (segments[0] & 0xff00) == 0xff00
        }
    }
}

/// Builds a redirect policy refusing plaintext downgrades, non-HTTP(S)
/// schemes, and private or local targets. Refusals surface as fetch errors
/// naming only the host, never the credential-bearing URL.
pub(crate) fn redirect_policy(cap: usize) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        let hops = attempt.previous().len();
        let scheme_from = attempt.previous().last().map(|url| url.scheme());
        if redirect_allowed(scheme_from, attempt.url(), hops, cap) {
            attempt.follow()
        } else {
            let host = attempt.url().host_str().unwrap_or("unknown host");
            let reason = if hops >= cap {
                format!("too many redirects (host {host})")
            } else if !target_is_public(attempt.url()) {
                format!("refusing redirect to a private or local target (host {host})")
            } else {
                format!("refusing insecure or unsupported redirect for host {host}")
            };
            attempt.error(reason)
        }
    })
}

pub const MAX_SUBSCRIPTION_SIZE: u64 = 10 * 1024 * 1024; // 10 MB
pub const MAX_SUBSCRIPTION_LINES: usize = 16_384;
#[derive(Debug, Error)]
pub enum FetchError {
    #[error("network error: {0}")]
    NetworkError(String),
    #[error("HTTP {status}: subscription request failed")]
    HttpError { status: u16 },
    #[error("file error: {0}")]
    FileError(#[from] std::io::Error),
    #[error("request timed out")]
    Timeout,
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("request construction failed: {0}")]
    RequestBuildError(String),
    #[error("response too large: {0}")]
    ResponseTooLarge(String),
    #[error("invalid UTF-8 encoding: {0}")]
    InvalidEncoding(String),
    #[error("subscription has more than {MAX_SUBSCRIPTION_LINES} lines")]
    TooManyLines,
}

impl FetchError {
    pub(crate) fn is_transient(&self) -> bool {
        match self {
            Self::Timeout => true,
            Self::NetworkError(_) => true,
            Self::HttpError { status } => matches!(status, 408 | 429 | 500..=599),
            Self::InvalidUrl(_) => false,
            Self::RequestBuildError(_) => false,
            Self::ResponseTooLarge(_) => false,
            Self::InvalidEncoding(_) => false,
            Self::FileError(_) => false,
            Self::TooManyLines => false,
        }
    }
}
pub async fn fetch_with_client(client: &reqwest::Client, url: &str) -> Result<String, FetchError> {
    fetch_with_targets_policy(client, url, true).await
}

/// Loopback-only fixtures; skips the initial public-target check so tests can
/// serve subscriptions from `127.0.0.1`. Production callers never see this
/// path: the equivalent service constructor is itself
/// `#[cfg(any(test, feature = "test-utils"))]`-gated.
#[cfg(any(test, feature = "test-utils"))]
pub async fn fetch_with_client_allow_private(
    client: &reqwest::Client,
    url: &str,
) -> Result<String, FetchError> {
    fetch_with_targets_policy(client, url, false).await
}

async fn fetch_with_targets_policy(
    client: &reqwest::Client,
    url: &str,
    enforce_public_targets: bool,
) -> Result<String, FetchError> {
    let parsed = reqwest::Url::parse(url).map_err(|e| FetchError::InvalidUrl(e.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(FetchError::InvalidUrl(format!(
            "unsupported scheme: {} (only http/https)",
            parsed.scheme()
        )));
    }
    if enforce_public_targets && !target_is_public(&parsed) {
        return Err(FetchError::InvalidUrl(format!(
            "refusing subscription target that is not a public host (host {})",
            parsed.host_str().unwrap_or("unknown host")
        )));
    }
    if parsed.scheme() == "http" {
        log::warn!("fetching subscription over plaintext HTTP — credentials may be exposed");
    }

    let response = client.get(parsed).send().await.map_err(|e| {
        if let Some(host) = private_target_rejection_host(&e) {
            FetchError::InvalidUrl(format!(
                "refusing DNS answer resolving to a private or local address (host {host})"
            ))
        } else if e.is_redirect() {
            FetchError::InvalidUrl(e.without_url().to_string())
        } else if e.is_timeout() {
            FetchError::Timeout
        } else if e.is_builder() {
            FetchError::RequestBuildError(e.without_url().to_string())
        } else {
            FetchError::NetworkError(e.without_url().to_string())
        }
    })?;

    let status = response.status();
    if !status.is_success() {
        return Err(FetchError::HttpError {
            status: status.as_u16(),
        });
    }

    if let Some(len) = response.content_length()
        && len > MAX_SUBSCRIPTION_SIZE
    {
        return Err(FetchError::ResponseTooLarge(format!(
            "{len} bytes (max {MAX_SUBSCRIPTION_SIZE})"
        )));
    }

    let mut data = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| {
            if e.is_timeout() {
                FetchError::Timeout
            } else {
                FetchError::NetworkError(e.without_url().to_string())
            }
        })?;
        if data.len().saturating_add(chunk.len()) as u64 > MAX_SUBSCRIPTION_SIZE {
            return Err(FetchError::ResponseTooLarge(format!(
                "> {MAX_SUBSCRIPTION_SIZE} bytes"
            )));
        }
        data.extend_from_slice(&chunk);
    }

    String::from_utf8(data).map_err(|e| FetchError::InvalidEncoding(e.to_string()))
}

pub fn fetch_from_file(path: &str) -> Result<String, FetchError> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    if !std::path::Path::new(path).is_absolute() {
        return Err(FetchError::FileError(std::io::Error::other(
            "subscription file path must be absolute",
        )));
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| {
            if e.raw_os_error() == Some(libc::ELOOP) {
                FetchError::FileError(std::io::Error::other(
                    "subscription source must not be a symbolic link",
                ))
            } else {
                FetchError::FileError(e)
            }
        })?;
    if !file.metadata()?.is_file() {
        return Err(FetchError::FileError(std::io::Error::other(
            "subscription source must be a regular file",
        )));
    }
    let mut data = String::new();
    file.take(MAX_SUBSCRIPTION_SIZE + 1)
        .read_to_string(&mut data)?;
    if data.len() as u64 > MAX_SUBSCRIPTION_SIZE {
        return Err(FetchError::FileError(std::io::Error::other(
            "subscription file exceeds 10 MiB",
        )));
    }
    Ok(data)
}

pub(crate) fn decode_raw_subscription_text(raw: &str) -> Cow<'_, str> {
    let trimmed = raw.trim();
    match decode_base64_tolerant(trimmed) {
        Ok(bytes) => Cow::Owned(String::from_utf8_lossy(&bytes).into_owned()),
        Err(_) => Cow::Borrowed(trimmed),
    }
}

pub(crate) fn split_subscription_lines(text: &str) -> Result<Vec<String>, FetchError> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if lines.len() >= MAX_SUBSCRIPTION_LINES {
            return Err(FetchError::TooManyLines);
        }
        lines.push(line.to_owned());
    }
    Ok(lines)
}

pub fn decode_subscription_content(raw: &str) -> Result<Vec<String>, FetchError> {
    let text = decode_raw_subscription_text(raw);
    split_subscription_lines(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    use std::net::IpAddr;
    use std::sync::Once;

    #[test]
    fn test_ip_guard_rejects_special_ranges() {
        for ip in [
            "0.0.0.1",
            "0.255.255.255",
            "224.0.0.1",
            "240.0.0.1",
            "ff02::1",
            "64:ff9b::7f00:1",
        ] {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(
                ip_is_private_or_local(ip),
                "{ip} must be rejected as private or local"
            );
        }
    }

    #[test]
    fn test_ip_guard_allows_public_addresses() {
        for ip in ["1.1.1.1", "2606:4700:4700::1111", "64:ff9b::808:808"] {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(
                !ip_is_private_or_local(ip),
                "{ip} must not be rejected as private or local"
            );
        }
    }

    #[test]
    fn test_ip_guard_nat64_embeds_ipv4_rules() {
        let nat64_loopback: IpAddr = "64:ff9b::7f00:1".parse().unwrap();
        assert!(ip_is_private_or_local(nat64_loopback));
        let nat64_public: IpAddr = "64:ff9b::808:808".parse().unwrap();
        assert!(!ip_is_private_or_local(nat64_public));
    }

    #[test]
    fn test_ip_guard_rejects_embedded_ipv4_and_special_ipv6_prefixes() {
        for ip in [
            "::127.0.0.1",
            "::10.0.0.1",
            "::ffff:0:127.0.0.1",
            "::ffff:0:10.0.0.1",
            "64:ff9b:1::1",
            "64:ff9b:1:ffff:ffff:ffff:ffff:ffff",
            "2002:7f00:1::1",
            "2002:a00:1::",
            "2002:c0a8:101::",
            "2002:a9fe:a9fe::",
        ] {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(ip_is_private_or_local(ip), "{ip} must be rejected");
        }
        for ip in ["2606:4700:4700::1111", "2002:808:808::1"] {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(!ip_is_private_or_local(ip), "{ip} must be allowed");
        }
    }

    #[test]
    fn test_host_guard_rejects_local_aliases_and_numeric_forms() {
        for host in [
            "localhost",
            "localhost.",
            "sub.localhost",
            "sub.localhost.",
            "localdomain",
            "sub.localdomain",
            "ip6-localhost",
            "ip6-loopback",
            "2130706433",
            "0x7f000001",
            "0177.0.0.1",
            "127.1",
            "127.0.0.1.",
            "::1",
            "[::1]",
            "[::ffff:7f00:1]",
        ] {
            assert!(
                host_is_private_or_local(host),
                "{host} must be rejected as local"
            );
        }
    }

    #[test]
    fn test_host_guard_allows_public_names_and_literals() {
        for host in [
            "example.com",
            "sub.example.com",
            "dns.adguard.com",
            "8.8.8.8",
            "1.1.1.1",
            "2606:4700:4700::1111",
            "2002:808:808::1",
        ] {
            assert!(
                !host_is_private_or_local(host),
                "{host} must be allowed as public"
            );
        }
    }

    fn test_client() -> reqwest::Client {
        static RUSTLS_PROVIDER: Once = Once::new();
        RUSTLS_PROVIDER.call_once(|| {
            let _ = rustls::crypto::ring::default_provider().install_default();
        });
        reqwest::Client::new()
    }

    #[test]
    fn test_decode_base64_content() {
        let uris = "vmess://example1\nvless://example2\nss://example3";
        let encoded = STANDARD.encode(uris);

        let result = decode_subscription_content(&encoded).unwrap();

        assert_eq!(
            result,
            vec!["vmess://example1", "vless://example2", "ss://example3"]
        );
    }

    #[test]
    fn test_decode_plain_content() {
        let plain = "vmess://example1\nvless://example2\nss://example3";

        let result = decode_subscription_content(plain).unwrap();

        assert_eq!(
            result,
            vec!["vmess://example1", "vless://example2", "ss://example3"]
        );
    }

    #[test]
    fn test_decode_filters_empty_lines() {
        let input = "vmess://a\n\n\nvless://b\n  \nss://c\n";
        let encoded = STANDARD.encode(input);

        let result = decode_subscription_content(&encoded).unwrap();

        assert_eq!(result, vec!["vmess://a", "vless://b", "ss://c"]);

        let plain_result = decode_subscription_content(input).unwrap();
        assert_eq!(plain_result, vec!["vmess://a", "vless://b", "ss://c"]);
    }

    #[test]
    fn decode_refuses_more_lines_than_cap() {
        let input = "x\n".repeat(16_385);
        assert!(matches!(
            decode_subscription_content(&input),
            Err(FetchError::TooManyLines)
        ));
    }

    #[test]
    fn local_import_refuses_oversized_and_special_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_SUBSCRIPTION_SIZE + 1).unwrap();
        assert!(fetch_from_file(path.to_str().unwrap()).is_err());
        assert!(fetch_from_file("/dev/zero").is_err());
    }

    #[test]
    fn local_import_refuses_relative_paths_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("subscription.txt");
        let content = "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443#A";
        std::fs::write(&real, content).unwrap();

        let relative = fetch_from_file("subscription.txt").unwrap_err().to_string();
        assert!(
            relative.contains("must be absolute"),
            "relative path must be refused: {relative}"
        );

        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let symlinked = fetch_from_file(link.to_str().unwrap())
            .unwrap_err()
            .to_string();
        assert!(
            symlinked.contains("must not be a symbolic link"),
            "symlink must be refused: {symlinked}"
        );

        assert_eq!(fetch_from_file(real.to_str().unwrap()).unwrap(), content);
    }

    #[test]
    fn test_fetch_from_file() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("subs.txt");
        let content = "vmess://test1\nvless://test2";
        std::fs::write(&file_path, content).unwrap();

        let result = fetch_from_file(file_path.to_str().unwrap()).unwrap();

        assert_eq!(result, content);
    }

    #[test]
    fn test_fetch_decode_parse_integration() {
        use crate::parser::parse_subscription_uris;
        use v2ray_rs_core::models::ProxyNode;

        let vmess_json = r#"{"add":"vmess.example.com","port":"443","id":"123e4567-e89b-12d3-a456-426614174000","ps":"VMess Node"}"#;
        let vmess_uri = format!(
            "vmess://{}",
            base64::engine::general_purpose::STANDARD.encode(vmess_json)
        );

        let ss_userinfo =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("aes-256-gcm:secret");
        let ss_uri = format!("ss://{}@ss.example.com:8388#SS%20Node", ss_userinfo);

        let content = format!(
            "{}\n{}\nvless://550e8400-e29b-41d4-a716-446655440000@vless.example.com:443#VLESS%20Node\ntrojan://pass@trojan.example.com:443#Trojan%20Node",
            vmess_uri, ss_uri
        );

        let encoded_content = STANDARD.encode(&content);

        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("subscription.txt");
        std::fs::write(&file_path, encoded_content).unwrap();

        let raw = fetch_from_file(file_path.to_str().unwrap()).unwrap();
        let uris = decode_subscription_content(&raw).unwrap();
        let import_result = parse_subscription_uris(&uris);

        assert_eq!(import_result.nodes.len(), 4);
        assert_eq!(import_result.errors.len(), 0);

        let protocols: Vec<_> = import_result
            .nodes
            .iter()
            .map(|n| match &n.node {
                ProxyNode::Vless(_) => "vless",
                ProxyNode::Vmess(_) => "vmess",
                ProxyNode::Shadowsocks(_) => "ss",
                ProxyNode::Trojan(_) => "trojan",
            })
            .collect();

        assert!(protocols.contains(&"vless"));
        assert!(protocols.contains(&"vmess"));
        assert!(protocols.contains(&"ss"));
        assert!(protocols.contains(&"trojan"));

        assert!(import_result.nodes.iter().all(|n| n.enabled));
    }

    #[test]
    fn is_transient_timeout() {
        assert!(FetchError::Timeout.is_transient());
    }

    #[test]
    fn is_transient_network_error() {
        assert!(FetchError::NetworkError("e".into()).is_transient());
    }

    #[test]
    fn is_transient_invalid_url() {
        assert!(!FetchError::InvalidUrl("bad".into()).is_transient());
    }

    #[test]
    fn is_transient_request_build_error() {
        assert!(!FetchError::RequestBuildError("bad".into()).is_transient());
    }

    #[test]
    fn is_transient_file_error() {
        assert!(!FetchError::FileError(std::io::Error::other("e")).is_transient());
    }

    #[test]
    fn is_transient_http_408() {
        assert!(FetchError::HttpError { status: 408 }.is_transient());
    }

    #[test]
    fn is_transient_http_429() {
        assert!(FetchError::HttpError { status: 429 }.is_transient());
    }

    #[test]
    fn is_transient_http_500() {
        assert!(FetchError::HttpError { status: 500 }.is_transient());
    }

    #[test]
    fn is_transient_http_503() {
        assert!(FetchError::HttpError { status: 503 }.is_transient());
    }

    #[test]
    fn is_transient_http_404() {
        assert!(!FetchError::HttpError { status: 404 }.is_transient());
    }

    #[test]
    fn is_transient_http_401() {
        assert!(!FetchError::HttpError { status: 401 }.is_transient());
    }

    #[test]
    fn invalid_url_display() {
        let err = FetchError::InvalidUrl("not-a-uri".into());
        let msg = err.to_string();
        assert!(
            msg.contains("invalid URL"),
            "expected 'invalid URL' in display, got: {msg}"
        );
    }
    #[tokio::test]
    async fn fetch_with_client_rejects_empty_host() {
        let client = test_client();
        let result = fetch_with_client(&client, "https://").await;
        assert!(
            matches!(result, Err(FetchError::InvalidUrl(_))),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn fetch_with_client_rejects_unsupported_scheme() {
        let client = test_client();
        let result = fetch_with_client(&client, "ftp://example.com").await;
        assert!(
            matches!(result, Err(FetchError::InvalidUrl(_))),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn fetch_error_display_omits_subscription_url() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}/sub");
        // Drop the listener without accepting so the connect refuses
        // immediately with a deterministic "connection refused" instead
        // of stalling on a half-closed accepted socket.
        drop(listener);

        let _ = test_client();
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(500))
            .build()
            .unwrap();
        let result = fetch_with_client_allow_private(&client, &url).await;
        let err = result.expect_err("connecting to a closed port must fail");
        let msg = err.to_string();
        assert!(
            !msg.contains(&addr.to_string()),
            "network error must not embed the subscription URL: {msg}"
        );
    }
    #[tokio::test]
    async fn http_error_display_omits_remote_body() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::task::spawn_blocking(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf);
            let body = "boom\r\nline2";
            let response = format!(
                "HTTP/1.1 500 Internal Server Error\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(response.as_bytes());
            let _ = sock.flush();
        });

        let _ = test_client();
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(500))
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let result = fetch_with_client_allow_private(&client, &format!("http://{addr}/sub")).await;
        let err = result.expect_err("HTTP 500 must fail");
        server.await.unwrap();
        let msg = err.to_string();
        assert_eq!(msg, "HTTP 500: subscription request failed");
        assert!(
            !msg.contains("boom"),
            "display must not embed the remote body: {msg:?}"
        );
        assert!(
            !msg.contains('\n') && !msg.contains('\r'),
            "display must not embed raw newlines: {msg:?}"
        );
    }

    #[test]
    fn https_to_https_allowed_within_cap() {
        let next = reqwest::Url::parse("https://example.com/sub").unwrap();
        assert!(redirect_allowed(Some("https"), &next, 0, 5));
        assert!(redirect_allowed(Some("https"), &next, 4, 5));
    }

    #[test]
    fn https_to_http_downgrade_refused() {
        let next = reqwest::Url::parse("http://example.com/sub").unwrap();
        assert!(!redirect_allowed(Some("https"), &next, 0, 5));
    }

    #[test]
    fn http_to_http_allowed_within_cap() {
        let next = reqwest::Url::parse("http://example.com/sub").unwrap();
        assert!(redirect_allowed(Some("http"), &next, 0, 5));
        assert!(redirect_allowed(None, &next, 0, 5));
    }

    #[test]
    fn exhausted_cap_refused() {
        let https = reqwest::Url::parse("https://example.com/sub").unwrap();
        let http = reqwest::Url::parse("http://example.com/sub").unwrap();
        assert!(!redirect_allowed(Some("https"), &https, 5, 5));
        assert!(!redirect_allowed(Some("http"), &http, 6, 5));
    }

    #[test]
    fn non_http_scheme_refused() {
        let ftp = reqwest::Url::parse("ftp://example.com/sub").unwrap();
        let file = reqwest::Url::parse("file:///etc/passwd").unwrap();
        assert!(!redirect_allowed(Some("https"), &ftp, 0, 5));
        assert!(!redirect_allowed(Some("http"), &file, 0, 5));
        assert!(!redirect_allowed(None, &ftp, 0, 5));
    }

    #[test]
    fn private_and_local_redirect_targets_refused() {
        for target in [
            "http://127.0.0.1:8080/sub",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.1.2.3/sub",
            "http://192.168.1.1/sub",
            "http://172.16.0.1/sub",
            "https://100.64.0.1/sub",
            "https://100.127.255.254/sub",
            "https://198.18.0.1/sub",
            "https://198.19.255.254/sub",
            "https://[::ffff:100.64.0.1]/sub",
            "https://[::ffff:198.18.0.1]/sub",
            "http://[::1]/sub",
            "http://[fe80::1]/sub",
            "http://[fc00::1]/sub",
            "http://[::127.0.0.1]/sub",
            "http://[::ffff:0:127.0.0.1]/sub",
            "http://[64:ff9b:1::1]/sub",
            "http://[2002:7f00:1::]/sub",
            "http://0.0.0.0/sub",
            "http://localhost/sub",
            "http://sub.localhost/sub",
            "http://localdomain/sub",
            "http://sub.localdomain/sub",
            "http://ip6-localhost/sub",
            "http://ip6-loopback/sub",
            "http://2130706433/sub",
            "http://0x7f000001/sub",
            "http://0177.0.0.1/sub",
            "http://127.1/sub",
        ] {
            let url = reqwest::Url::parse(target).unwrap();
            assert!(
                !redirect_allowed(Some("https"), &url, 0, 5),
                "private redirect target allowed: {target}"
            );
        }
    }

    #[test]
    fn public_redirect_targets_allowed() {
        for target in [
            "https://example.com/sub",
            "https://sub.example.org/next",
            "https://dns.example.com/dns-query",
            "http://198.51.100.7/sub",
            "https://[2001:db8::1]/sub",
            "https://[2606:4700:4700::1111]/sub",
            "https://[64:ff9b::808:808]/sub",
            "https://[2002:808:808::1]/sub",
            "https://example.com:8443/path?q=1",
        ] {
            let url = reqwest::Url::parse(target).unwrap();
            assert!(
                redirect_allowed(Some("http"), &url, 0, 5),
                "public redirect target refused: {target}"
            );
        }
    }

    #[test]
    fn subscription_url_predicate_matches_target_policy() {
        for url in [
            "http://127.0.0.1:8080/sub",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]/sub",
            "http://[::ffff:10.0.0.1]/sub",
            "https://localhost/sub",
            "https://sub.localhost/sub",
            "http://localhost./sub",
            "http://x.localhost./sub",
            "http://127.0.0.1./sub",
            "http://10.1.2.3/sub",
            "http://192.168.1.1/sub",
            "http://172.16.0.1/sub",
            "https://100.64.0.1/sub",
            "https://198.18.0.1/sub",
            "http://0.0.0.0/sub",
            "http://255.255.255.255/sub",
            "http://[fe80::1]/sub",
            "http://[fc00::1]/sub",
            "http://[::127.0.0.1]/sub",
            "http://[::ffff:0:10.0.0.1]/sub",
            "http://[64:ff9b:1::1]/sub",
            "http://[2002:7f00:1::]/sub",
            "http://localdomain/sub",
            "http://sub.localdomain/sub",
            "http://ip6-localhost/sub",
            "http://ip6-loopback/sub",
            "http://2130706433/sub",
            "http://0x7f000001/sub",
            "http://0177.0.0.1/sub",
            "http://127.1/sub",
            "ftp://example.com/sub",
            "not a url",
        ] {
            assert!(!subscription_url_is_public(url), "accepted: {url}");
        }
        for url in [
            "https://example.com/sub",
            "https://dns.example.com/dns-query",
            "http://198.51.100.7/sub",
            "https://[2001:db8::1]/sub",
            "https://[2606:4700:4700::1111]/sub",
            "https://[64:ff9b::808:808]/sub",
            "https://[2002:808:808::1]/sub",
        ] {
            assert!(subscription_url_is_public(url), "refused: {url}");
        }
    }

    #[tokio::test]
    async fn fetch_with_client_rejects_private_initial_urls() {
        let client = test_client();
        for url in [
            "http://127.0.0.1:8080/sub",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]:8080/sub",
            "http://[::ffff:10.0.0.1]/sub",
            "https://localhost/sub",
        ] {
            let err = fetch_with_client(&client, url).await.unwrap_err();
            assert!(matches!(err, FetchError::InvalidUrl(_)), "{url}: {err:?}");
            assert!(!err.is_transient(), "{url}: refusal must not retry");
        }
    }

    struct StaticResolver {
        addrs: Vec<std::net::SocketAddr>,
    }

    impl Resolve for StaticResolver {
        fn resolve(&self, _name: Name) -> Resolving {
            let addrs = self.addrs.clone();
            Box::pin(std::future::ready(Ok(Box::new(addrs.into_iter()) as Addrs)))
        }
    }

    #[tokio::test]
    async fn resolver_rejects_any_private_dns_answer() {
        let resolver = PublicTargetsResolver::with_inner(Arc::new(StaticResolver {
            addrs: vec!["8.8.8.8:0".parse().unwrap(), "127.0.0.1:0".parse().unwrap()],
        }));
        let name = std::str::FromStr::from_str("rebind.example.com").unwrap();

        let result = resolver.resolve(name).await;

        assert!(
            result.is_err(),
            "a lookup containing a private answer must be rejected"
        );
    }

    #[tokio::test]
    async fn resolver_allows_public_dns_answers() {
        let resolver = PublicTargetsResolver::with_inner(Arc::new(StaticResolver {
            addrs: vec!["8.8.8.8:0".parse().unwrap(), "1.1.1.1:0".parse().unwrap()],
        }));
        let name = std::str::FromStr::from_str("example.com").unwrap();

        let addrs = resolver.resolve(name).await.unwrap();

        assert_eq!(addrs.count(), 2);
    }

    #[test]
    fn ip_guard_rejects_additional_rfc6890_non_global_ranges() {
        for ip in ["fec0::1", "2001::1", "100::1", "2001:2::1", "192.0.0.1"] {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(ip_is_private_or_local(ip), "{ip} must be rejected");
        }
        for ip in ["1.1.1.1", "2001:db8::1"] {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(!ip_is_private_or_local(ip), "{ip} must stay allowed");
        }
    }

    #[test]
    fn decode_base64_tolerant_handles_whitespace_and_unpadded() {
        let payload = "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443";
        let std_b64 = STANDARD.encode(payload);
        let wrapped = format!("  {}\r\n{}\n", &std_b64[..10], &std_b64[10..]);
        assert_eq!(
            decode_base64_tolerant(&wrapped).unwrap(),
            payload.as_bytes()
        );
        let unpadded = URL_SAFE_NO_PAD.encode(payload);
        assert_eq!(
            decode_base64_tolerant(&unpadded).unwrap(),
            payload.as_bytes()
        );
    }

    #[test]
    fn response_too_large_and_invalid_encoding_are_non_transient() {
        assert!(!FetchError::ResponseTooLarge("big".into()).is_transient());
        assert!(!FetchError::InvalidEncoding("bad".into()).is_transient());
    }

    #[tokio::test]
    async fn redirect_refusal_maps_to_non_transient_invalid_url() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::task::spawn_blocking(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf);
            let response = "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = sock.write_all(response.as_bytes());
            let _ = sock.flush();
        });

        let _ = test_client();
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(redirect_policy(1))
            .build()
            .unwrap();
        let err = fetch_with_client_allow_private(&client, &format!("http://{addr}/start"))
            .await
            .unwrap_err();
        server.await.unwrap();
        assert!(matches!(err, FetchError::InvalidUrl(_)), "{err:?}");
        assert!(!err.is_transient());
    }

    #[tokio::test]
    async fn oversized_invalid_utf8_and_midstream_timeout_are_classified() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        async fn serve_raw(raw: Vec<u8>, pause: Option<Duration>) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::task::spawn_blocking(move || {
                if let Ok((mut sock, _)) = listener.accept() {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf);
                    let _ = sock.write_all(&raw);
                    let _ = sock.flush();
                    if let Some(d) = pause {
                        std::thread::sleep(d);
                    }
                }
            });
            format!("http://{addr}/sub")
        }

        let _ = test_client();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(200))
            .build()
            .unwrap();

        let big_len = MAX_SUBSCRIPTION_SIZE + 1;
        let big_url = serve_raw(
            format!("HTTP/1.1 200 OK\r\nContent-Length: {big_len}\r\nConnection: close\r\n\r\n")
                .into_bytes(),
            None,
        )
        .await;
        let err = fetch_with_client_allow_private(&client, &big_url)
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::ResponseTooLarge(_)), "{err:?}");
        assert!(!err.is_transient());

        let mut bad_utf8 =
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n".to_vec();
        bad_utf8.extend_from_slice(&[0xff, 0xfe]);
        let utf8_url = serve_raw(bad_utf8, None).await;
        let err = fetch_with_client_allow_private(&client, &utf8_url)
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::InvalidEncoding(_)), "{err:?}");
        assert!(!err.is_transient());

        let stall_url = serve_raw(
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nabc".to_vec(),
            Some(Duration::from_millis(500)),
        )
        .await;
        let err = fetch_with_client_allow_private(&client, &stall_url)
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Timeout), "{err:?}");
        assert!(err.is_transient());
    }

    #[tokio::test]
    async fn private_target_rejection_reports_rejected_host_field() {
        let _ = test_client();
        let resolver = PublicTargetsResolver::with_inner(Arc::new(StaticResolver {
            addrs: vec!["127.0.0.1:0".parse().unwrap()],
        }));
        let client = reqwest::Client::builder()
            .no_proxy()
            .dns_resolver(resolver)
            .timeout(Duration::from_millis(500))
            .build()
            .unwrap();
        let err = fetch_with_client(&client, "http://rebind.example.invalid/sub")
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, FetchError::InvalidUrl(_)), "{err:?}");
        assert!(msg.contains("rebind.example.invalid"), "{msg}");
    }
}
