use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::IpAddr;

use super::settings::BackendType;
use super::validation::validate_dns_rule_match;

/// Server tags the auto-split DNS plane attaches derived domain lists to.
pub const AUTO_SPLIT_REMOTE_TAG: &str = "remote";
pub const AUTO_SPLIT_DOMESTIC_TAG: &str = "domestic";

/// Server tags the generators synthesize themselves; a user server with one of
/// these tags would collide with a generated entry at backend startup.
const RESERVED_SERVER_TAGS: &[&str] = &["hosts", "fakeip", "sys-dns-bootstrap", "tun-dns-fallback"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DnsProtocol {
    Udp,
    Tcp,
    Doh,
    Dot,
    Doq,
    H3,
}

impl DnsProtocol {
    pub fn default_port(self) -> u16 {
        match self {
            DnsProtocol::Udp | DnsProtocol::Tcp => 53,
            DnsProtocol::Doh | DnsProtocol::H3 => 443,
            DnsProtocol::Dot | DnsProtocol::Doq => 853,
        }
    }

    pub fn server_address(&self, address: &str, port: Option<u16>) -> String {
        let default_port = self.default_port();
        let port = port.unwrap_or(default_port);
        let host = format_host(address);

        match self {
            DnsProtocol::Udp => format!("{host}:{port}"),
            DnsProtocol::Tcp => format!("tcp://{host}:{port}"),
            DnsProtocol::Doh => {
                if port == default_port {
                    format!("https://{host}/dns-query")
                } else {
                    format!("https://{host}:{port}/dns-query")
                }
            }
            DnsProtocol::Dot => {
                if port == default_port {
                    format!("tls://{host}")
                } else {
                    format!("tls://{host}:{port}")
                }
            }
            DnsProtocol::Doq => {
                if port == default_port {
                    format!("quic://{host}")
                } else {
                    format!("quic://{host}:{port}")
                }
            }
            DnsProtocol::H3 => {
                if port == default_port {
                    format!("h3://{host}/dns-query")
                } else {
                    format!("h3://{host}:{port}/dns-query")
                }
            }
        }
    }

    pub fn fallback_protocol_for_backend(self, backend: BackendType) -> Option<Self> {
        match (backend, self) {
            (BackendType::V2ray, DnsProtocol::Dot | DnsProtocol::Doq | DnsProtocol::H3) => {
                Some(DnsProtocol::Doh)
            }
            // xray 26.11.9 has no DoT or DoQ: `tls://` and `quic://` addresses
            // are parsed as literal domains, so only DoH stays reachable.
            (BackendType::Xray, DnsProtocol::Dot | DnsProtocol::Doq | DnsProtocol::H3) => {
                Some(DnsProtocol::Doh)
            }
            _ => None,
        }
    }

    pub fn effective_for_backend(self, backend: BackendType) -> Self {
        self.fallback_protocol_for_backend(backend).unwrap_or(self)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DnsServerConfig {
    pub tag: String,
    pub protocol: DnsProtocol,
    pub address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detour: Option<String>,
}

impl DnsServerConfig {
    /// Anything but an explicit "direct" follows the default route, which under
    /// TUN is the proxy — including the "proxy" value the server dialog stores.
    pub fn detours_direct(&self) -> bool {
        self.detour.as_deref() == Some("direct")
    }

    /// A loopback/private/link-local/unique-local IP literal routed through the
    /// proxy chain would resolve against the remote network, where it is
    /// unreachable or points at the wrong host. Hostname-addressed servers and
    /// the v2ray backend are never flagged.
    pub fn resolves_via_proxy_private(&self, backend: BackendType, _tun_enabled: bool) -> bool {
        let private = self.private_dns_ip();
        if !private {
            return false;
        }
        match backend {
            BackendType::V2ray => false,
            BackendType::SingBox => self.detour.as_deref().is_some_and(|d| d != "direct"),
            BackendType::Xray => !self.detours_direct(),
        }
    }

    fn private_dns_ip(&self) -> bool {
        let Ok(ip) = self.address.trim().parse::<IpAddr>() else {
            return false;
        };
        match ip {
            IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
            IpAddr::V6(v6) => {
                if let Some(v4) = v6.to_ipv4_mapped() {
                    return v4.is_private() || v4.is_loopback() || v4.is_link_local();
                }
                v6.is_loopback()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || v6.is_unicast_link_local()
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsStrategy {
    #[default]
    PreferIpv4,
    PreferIpv6,
    Ipv4Only,
    Ipv6Only,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DnsRuleMatch {
    GeoSite { category: String },
    DomainSuffix { suffix: String },
    DomainKeyword { keyword: String },
    DomainFull { domain: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DnsRule {
    pub match_condition: DnsRuleMatch,
    pub server_tag: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FakeIpConfig {
    #[serde(default = "default_fakeip_enabled")]
    pub enabled: bool,
    #[serde(default = "default_fakeip_inet4")]
    pub inet4_range: String,
    #[serde(default = "default_fakeip_inet6")]
    pub inet6_range: String,
}

fn default_fakeip_enabled() -> bool {
    false
}

fn default_fakeip_inet4() -> String {
    "198.18.0.0/15".into()
}

fn default_fakeip_inet6() -> String {
    "fc00::/18".into()
}

impl Default for FakeIpConfig {
    fn default() -> Self {
        Self {
            enabled: default_fakeip_enabled(),
            inet4_range: default_fakeip_inet4(),
            inet6_range: default_fakeip_inet6(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostOverride {
    pub domain: String,
    pub ip: String,
}

impl DnsStrategy {
    /// xray collapses `Prefer*` to one family (`UseIPv4` / `UseIPv6`), so an
    /// address of the other family is unusable there.
    pub fn ipv4(self) -> bool {
        matches!(self, Self::PreferIpv4 | Self::Ipv4Only)
    }
}

impl HostOverride {
    pub fn matches_strategy(&self, strategy: DnsStrategy) -> bool {
        self.ip
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_ipv4() == strategy.ipv4())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "DnsConfigWire")]
pub struct DnsConfig {
    pub enabled: bool,
    #[serde(default)]
    pub strategy: DnsStrategy,
    pub servers: Vec<DnsServerConfig>,
    #[serde(default)]
    pub rules: Vec<DnsRule>,
    #[serde(default)]
    pub fakeip: FakeIpConfig,
    #[serde(default)]
    pub disable_cache: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_subnet: Option<String>,
    #[serde(default)]
    pub hosts: Vec<HostOverride>,
    #[serde(default)]
    pub use_custom_rules: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct DnsConfigWire {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    strategy: DnsStrategy,
    servers: Option<Vec<DnsServerConfig>>,
    remote: Option<LegacyDnsServer>,
    domestic: Option<LegacyDnsServer>,
    #[serde(default)]
    rules: Vec<DnsRule>,
    #[serde(default)]
    fakeip: FakeIpConfig,
    #[serde(default)]
    disable_cache: bool,
    #[serde(default)]
    client_subnet: Option<String>,
    #[serde(default)]
    hosts: Vec<HostOverride>,
    #[serde(default)]
    use_custom_rules: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct LegacyDnsServer {
    protocol: LegacyDnsProtocol,
    address: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LegacyDnsProtocol {
    Plain,
    DoH,
}

impl From<DnsConfigWire> for DnsConfig {
    fn from(wire: DnsConfigWire) -> Self {
        let servers = match wire.servers {
            Some(servers) => servers,
            None => {
                if let (Some(remote), Some(domestic)) = (wire.remote, wire.domestic) {
                    vec![
                        migrate_legacy_server("remote", remote),
                        migrate_legacy_server("domestic", domestic),
                    ]
                } else {
                    DnsConfig::default().servers
                }
            }
        };

        Self {
            enabled: wire.enabled,
            strategy: wire.strategy,
            servers,
            rules: wire.rules,
            fakeip: wire.fakeip,
            disable_cache: wire.disable_cache,
            client_subnet: wire.client_subnet,
            hosts: wire.hosts,
            use_custom_rules: wire.use_custom_rules,
        }
    }
}

fn migrate_legacy_server(tag: &str, legacy: LegacyDnsServer) -> DnsServerConfig {
    let detour = match tag {
        "remote" => Some("proxy".to_string()),
        "domestic" => Some("direct".to_string()),
        _ => None,
    };
    DnsServerConfig {
        tag: tag.to_string(),
        protocol: match legacy.protocol {
            LegacyDnsProtocol::Plain => DnsProtocol::Udp,
            LegacyDnsProtocol::DoH => DnsProtocol::Doh,
        },
        address: legacy.address,
        port: None,
        detour,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DnsProviderPreset {
    pub name: String,
    pub description: String,
    pub servers: Vec<DnsServerConfig>,
    pub strategy: DnsStrategy,
}

fn standard_preset(
    name: &str,
    desc: &str,
    remote_addr: &str,
    domestic_addr: &str,
) -> DnsProviderPreset {
    DnsProviderPreset {
        name: name.to_string(),
        description: desc.to_string(),
        servers: vec![
            DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: remote_addr.to_string(),
                port: None,
                detour: Some("proxy".to_string()),
            },
            DnsServerConfig {
                tag: "domestic".to_string(),
                protocol: DnsProtocol::Udp,
                address: domestic_addr.to_string(),
                port: None,
                detour: Some("direct".to_string()),
            },
        ],
        strategy: DnsStrategy::PreferIpv4,
    }
}

pub fn builtin_dns_presets() -> Vec<DnsProviderPreset> {
    vec![
        standard_preset(
            "Cloudflare",
            "Cloudflare DNS - DoH primary, UDP fallback",
            "1.1.1.1",
            "1.0.0.1",
        ),
        standard_preset(
            "Cloudflare Family",
            "Cloudflare Family DNS - Blocks malware/adult content",
            "1.1.1.3",
            "1.0.0.3",
        ),
        standard_preset(
            "Google",
            "Google Public DNS - DoH primary, UDP fallback",
            "8.8.8.8",
            "8.8.4.4",
        ),
        standard_preset(
            "AdGuard",
            "AdGuard DNS - Blocks ads and trackers",
            "dns.adguard.com",
            "94.140.14.14",
        ),
        standard_preset(
            "AdGuard Family",
            "AdGuard Family DNS - Blocks ads and adult content",
            "dns-family.adguard.com",
            "94.140.14.15",
        ),
        standard_preset(
            "Quad9",
            "Quad9 DNS - Blocks malicious domains",
            "dns.quad9.net",
            "9.9.9.9",
        ),
        standard_preset(
            "Ali DNS",
            "Alibaba DNS - Optimized for China",
            "dns.alidns.com",
            "223.5.5.5",
        ),
        standard_preset(
            "Yandex DNS",
            "Yandex DNS - Basic protection",
            "common.dot.dns.yandex.net",
            "77.88.8.8",
        ),
    ]
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            strategy: DnsStrategy::default(),
            servers: vec![
                DnsServerConfig {
                    tag: "remote".to_string(),
                    protocol: DnsProtocol::Doh,
                    address: "1.1.1.1".to_string(),
                    port: None,
                    detour: Some("proxy".to_string()),
                },
                DnsServerConfig {
                    tag: "domestic".to_string(),
                    protocol: DnsProtocol::Udp,
                    address: "223.5.5.5".to_string(),
                    port: None,
                    detour: Some("direct".to_string()),
                },
            ],
            rules: Vec::new(),
            fakeip: FakeIpConfig::default(),
            disable_cache: false,
            client_subnet: None,
            hosts: Vec::new(),
            use_custom_rules: false,
        }
    }
}

impl DnsConfig {
    pub fn has_server_tag(&self, tag: &str) -> bool {
        self.servers.iter().any(|s| s.tag == tag)
    }

    pub fn validate(&self) -> Result<(), DnsValidationError> {
        if self.enabled && self.servers.is_empty() {
            return Err(DnsValidationError::NoServers);
        }

        let mut tags = HashSet::new();
        for server in &self.servers {
            if server.tag.is_empty() {
                return Err(DnsValidationError::EmptyServerTag);
            }
            if server.tag.chars().any(char::is_control) {
                return Err(DnsValidationError::ControlServerTag);
            }
            if RESERVED_SERVER_TAGS.contains(&server.tag.as_str()) {
                return Err(DnsValidationError::ReservedServerTag(server.tag.clone()));
            }
            if !valid_dns_address(&server.address) {
                return Err(DnsValidationError::InvalidServerAddress(
                    server.address.clone(),
                ));
            }
            if server.port == Some(0) {
                return Err(DnsValidationError::InvalidServerPort(server.tag.clone()));
            }
            if !tags.insert(&server.tag) {
                return Err(DnsValidationError::DuplicateServerTag(server.tag.clone()));
            }
        }

        self.validate_server_detours()?;
        self.validate_client_subnet_and_hosts()?;

        for rule in &self.rules {
            if rule.server_tag.chars().any(char::is_control) {
                return Err(DnsValidationError::ControlServerTag);
            }
            if !tags.contains(&rule.server_tag) {
                return Err(DnsValidationError::InvalidRuleServerTag(
                    rule.server_tag.clone(),
                ));
            }
            if let Err(error) = validate_dns_rule_match(&rule.match_condition) {
                return Err(DnsValidationError::InvalidRuleMatch(error.to_string()));
            }
        }

        if self.fakeip.enabled {
            match self.fakeip.inet4_range.parse::<IpNet>() {
                Ok(net) if net.addr().is_ipv4() => {}
                _ => {
                    return Err(DnsValidationError::InvalidFakeIpCidr {
                        field: "inet4_range".to_string(),
                        value: self.fakeip.inet4_range.clone(),
                    });
                }
            }

            match self.fakeip.inet6_range.parse::<IpNet>() {
                Ok(net) if net.addr().is_ipv6() => {}
                _ => {
                    return Err(DnsValidationError::InvalidFakeIpCidr {
                        field: "inet6_range".to_string(),
                        value: self.fakeip.inet6_range.clone(),
                    });
                }
            }
        }

        Ok(())
    }

    /// TUN always generates a DNS plane, so TUN-derived fields must be valid
    /// even when the user DNS section is disabled.
    pub fn validate_for_runtime(&self, tun_enabled: bool) -> Result<(), DnsValidationError> {
        if self.enabled {
            return self.validate();
        }
        if tun_enabled {
            self.validate_client_subnet_and_hosts()?;
        }
        Ok(())
    }

    /// Rejects any explicit server detour outside `"direct"` and `"proxy"`.
    pub fn validate_server_detours(&self) -> Result<(), DnsValidationError> {
        for server in &self.servers {
            if let Some(detour) = server.detour.as_deref()
                && !matches!(detour, "direct" | "proxy")
            {
                return Err(DnsValidationError::InvalidServerDetour {
                    tag: server.tag.clone(),
                    detour: detour.to_string(),
                });
            }
        }
        Ok(())
    }

    fn validate_client_subnet_and_hosts(&self) -> Result<(), DnsValidationError> {
        if let Some(ref subnet) = self.client_subnet
            && subnet.parse::<std::net::IpAddr>().is_err()
        {
            return Err(DnsValidationError::InvalidClientSubnet(subnet.clone()));
        }

        for host in &self.hosts {
            if !valid_host_domain(&host.domain) || host.ip.parse::<IpAddr>().is_err() {
                return Err(DnsValidationError::InvalidHostOverride(format!(
                    "{} -> {}",
                    host.domain, host.ip
                )));
            }
        }

        Ok(())
    }

    pub fn apply_dns_preset(&mut self, preset: &DnsProviderPreset) {
        self.servers = preset.servers.clone();
        self.strategy = preset.strategy;
        self.enabled = true;
        self.rules
            .retain(|r| self.servers.iter().any(|s| s.tag == r.server_tag));
    }
}

#[derive(Clone, PartialEq, Eq, thiserror::Error)]
pub enum DnsValidationError {
    #[error("dns enabled but no servers configured")]
    NoServers,
    #[error("duplicate server tag")]
    DuplicateServerTag(String),
    #[error("empty DNS server tag")]
    EmptyServerTag,
    #[error("DNS server tag contains control characters")]
    ControlServerTag,
    #[error("DNS server tag is reserved for generated entries")]
    ReservedServerTag(String),
    #[error("invalid DNS server address")]
    InvalidServerAddress(String),
    #[error("invalid DNS server port 0")]
    InvalidServerPort(String),
    #[error("invalid DNS server detour (allowed: direct, proxy)")]
    InvalidServerDetour { tag: String, detour: String },
    #[error("invalid DNS rule matcher")]
    InvalidRuleMatch(String),
    #[error("invalid DNS host override")]
    InvalidHostOverride(String),
    #[error("invalid client_subnet IP")]
    InvalidClientSubnet(String),
    #[error("DNS rule references non-existent server tag")]
    InvalidRuleServerTag(String),
    #[error("invalid FakeIP CIDR for {field}")]
    InvalidFakeIpCidr { field: String, value: String },
}

impl std::fmt::Debug for DnsValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoServers => f.write_str("NoServers"),
            Self::DuplicateServerTag(_) => f.write_str("DuplicateServerTag(<redacted>)"),
            Self::EmptyServerTag => f.write_str("EmptyServerTag"),
            Self::ControlServerTag => f.write_str("ControlServerTag"),
            Self::ReservedServerTag(_) => f.write_str("ReservedServerTag(<redacted>)"),
            Self::InvalidServerAddress(_) => f.write_str("InvalidServerAddress(<redacted>)"),
            Self::InvalidServerPort(_) => f.write_str("InvalidServerPort(<redacted>)"),
            Self::InvalidServerDetour { .. } => f.write_str("InvalidServerDetour(<redacted>)"),
            Self::InvalidRuleMatch(_) => f.write_str("InvalidRuleMatch(<redacted>)"),
            Self::InvalidHostOverride(_) => f.write_str("InvalidHostOverride(<redacted>)"),
            Self::InvalidClientSubnet(_) => f.write_str("InvalidClientSubnet(<redacted>)"),
            Self::InvalidRuleServerTag(_) => f.write_str("InvalidRuleServerTag(<redacted>)"),
            Self::InvalidFakeIpCidr { field, .. } => f
                .debug_struct("InvalidFakeIpCidr")
                .field("field", field)
                .finish(),
        }
    }
}

fn format_host(address: &str) -> String {
    if address.contains(':') && !address.starts_with('[') {
        format!("[{address}]")
    } else {
        address.to_string()
    }
}

fn valid_dns_address(address: &str) -> bool {
    if address.parse::<IpAddr>().is_ok() {
        return true;
    }
    valid_host_domain(address)
}

fn valid_host_domain(domain: &str) -> bool {
    if domain.is_empty() || domain.len() > 253 || domain.starts_with('.') || domain.ends_with('.') {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels
        .iter()
        .all(|label| !label.is_empty() && label.chars().all(|c| c.is_ascii_digit()))
    {
        return false;
    }
    labels.iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(address: &str, detour: Option<&str>) -> DnsServerConfig {
        DnsServerConfig {
            tag: "domestic".to_string(),
            protocol: DnsProtocol::Udp,
            address: address.to_string(),
            port: None,
            detour: detour.map(str::to_string),
        }
    }

    #[test]
    fn test_resolves_via_proxy_private_matrix() {
        let flagged = [
            "127.0.0.1",
            "::1",
            "10.1.2.3",
            "172.20.0.1",
            "192.168.1.1",
            "169.254.1.1",
            "fe80::1",
            "fd00::1",
        ];
        let not_flagged = ["1.1.1.1", "dns.google"];
        let detours: [Option<&str>; 3] = [Some("proxy"), Some("direct"), None];

        for address in flagged {
            for detour in detours {
                let s = server(address, detour);
                // sing-box: only an explicit "direct" detour clears the flag.
                assert_eq!(
                    s.resolves_via_proxy_private(BackendType::SingBox, true),
                    detour.is_some_and(|d| d != "direct"),
                    "{address} {detour:?}"
                );
                // xray (with or without TUN): direct is routed directly, everything else flagged.
                assert_eq!(
                    s.resolves_via_proxy_private(BackendType::Xray, true),
                    detour != Some("direct"),
                    "{address} {detour:?}"
                );
                assert_eq!(
                    s.resolves_via_proxy_private(BackendType::Xray, false),
                    detour != Some("direct"),
                    "{address} {detour:?} xray tun off"
                );
                // v2ray is never flagged.
                assert!(
                    !s.resolves_via_proxy_private(BackendType::V2ray, true),
                    "{address} v2ray"
                );
                assert!(
                    !s.resolves_via_proxy_private(BackendType::V2ray, false),
                    "{address} v2ray"
                );
            }
        }

        for address in not_flagged {
            for detour in detours {
                let s = server(address, detour);
                assert!(
                    !s.resolves_via_proxy_private(BackendType::SingBox, true),
                    "{address} {detour:?}"
                );
                assert!(
                    !s.resolves_via_proxy_private(BackendType::Xray, true),
                    "{address} {detour:?}"
                );
                assert!(
                    !s.resolves_via_proxy_private(BackendType::Xray, false),
                    "{address} {detour:?}"
                );
                assert!(
                    !s.resolves_via_proxy_private(BackendType::V2ray, true),
                    "{address}"
                );
            }
        }
    }

    #[test]
    fn test_resolves_via_proxy_private_address_edges() {
        // IPv4-mapped IPv6 normalized and classified by the v4 ranges.
        assert!(
            server("::ffff:127.0.0.1", Some("proxy"))
                .resolves_via_proxy_private(BackendType::SingBox, true)
        );
        // Unspecified address matches none of the listed ranges.
        assert!(
            !server("0.0.0.0", Some("proxy"))
                .resolves_via_proxy_private(BackendType::SingBox, true)
        );
        // Zone ids make it a non-literal for parsing purposes.
        assert!(
            !server("fe80::1%eth0", Some("proxy"))
                .resolves_via_proxy_private(BackendType::SingBox, true)
        );
        // Surrounding whitespace is trimmed before parsing.
        assert!(
            server(" 10.0.0.1 ", Some("proxy"))
                .resolves_via_proxy_private(BackendType::SingBox, true)
        );
        // Unparseable addresses never panic and are never flagged.
        assert!(
            !server("999.1.1.1", Some("proxy"))
                .resolves_via_proxy_private(BackendType::SingBox, true)
        );
        assert!(!server("", Some("proxy")).resolves_via_proxy_private(BackendType::SingBox, true));
    }

    #[test]
    fn test_dns_protocol_udp_default_port() {
        let addr = DnsProtocol::Udp.server_address("8.8.8.8", None);
        assert_eq!(addr, "8.8.8.8:53");
    }

    #[test]
    fn test_dns_protocol_udp_custom_port() {
        let addr = DnsProtocol::Udp.server_address("8.8.8.8", Some(5353));
        assert_eq!(addr, "8.8.8.8:5353");
    }

    #[test]
    fn test_dns_protocol_udp_default_port_explicit() {
        let addr = DnsProtocol::Udp.server_address("8.8.8.8", Some(53));
        assert_eq!(addr, "8.8.8.8:53");
    }

    #[test]
    fn test_dns_protocol_brackets_bare_ipv6_literals() {
        let v6 = "2606:4700:4700::1111";
        assert_eq!(
            DnsProtocol::Udp.server_address(v6, Some(5353)),
            "[2606:4700:4700::1111]:5353"
        );
        assert_eq!(
            DnsProtocol::Doh.server_address(v6, None),
            "https://[2606:4700:4700::1111]/dns-query"
        );
        assert_eq!(
            DnsProtocol::Tcp.server_address(v6, Some(53)),
            "tcp://[2606:4700:4700::1111]:53"
        );
        assert_eq!(
            DnsProtocol::Dot.server_address(v6, None),
            "tls://[2606:4700:4700::1111]"
        );
    }

    #[test]
    fn test_dns_protocol_tcp_default_port() {
        let addr = DnsProtocol::Tcp.server_address("8.8.8.8", None);
        assert_eq!(addr, "tcp://8.8.8.8:53");
    }

    #[test]
    fn test_dns_protocol_doh_default_port() {
        let addr = DnsProtocol::Doh.server_address("1.1.1.1", None);
        assert_eq!(addr, "https://1.1.1.1/dns-query");
    }

    #[test]
    fn test_dns_protocol_doh_custom_port() {
        let addr = DnsProtocol::Doh.server_address("1.1.1.1", Some(8443));
        assert_eq!(addr, "https://1.1.1.1:8443/dns-query");
    }

    #[test]
    fn test_dns_protocol_dot_default_port() {
        let addr = DnsProtocol::Dot.server_address("1.1.1.1", None);
        assert_eq!(addr, "tls://1.1.1.1");
    }

    #[test]
    fn test_dns_protocol_dot_custom_port() {
        let addr = DnsProtocol::Dot.server_address("1.1.1.1", Some(8530));
        assert_eq!(addr, "tls://1.1.1.1:8530");
    }

    #[test]
    fn test_dns_protocol_doq_default_port() {
        let addr = DnsProtocol::Doq.server_address("dns.adguard.com", None);
        assert_eq!(addr, "quic://dns.adguard.com");
    }

    #[test]
    fn test_dns_protocol_doq_custom_port() {
        let addr = DnsProtocol::Doq.server_address("dns.adguard.com", Some(784));
        assert_eq!(addr, "quic://dns.adguard.com:784");
    }

    #[test]
    fn test_dns_protocol_h3_default_port() {
        let addr = DnsProtocol::H3.server_address("dns.google", None);
        assert_eq!(addr, "h3://dns.google/dns-query");
    }

    #[test]
    fn test_dns_protocol_h3_custom_port() {
        let addr = DnsProtocol::H3.server_address("dns.google", Some(1443));
        assert_eq!(addr, "h3://dns.google:1443/dns-query");
    }

    #[test]
    fn test_dns_protocol_backend_matrix() {
        let cases: [(DnsProtocol, BackendType, Option<DnsProtocol>, DnsProtocol); 18] = [
            (
                DnsProtocol::Udp,
                BackendType::SingBox,
                None,
                DnsProtocol::Udp,
            ),
            (
                DnsProtocol::Tcp,
                BackendType::SingBox,
                None,
                DnsProtocol::Tcp,
            ),
            (
                DnsProtocol::Doh,
                BackendType::SingBox,
                None,
                DnsProtocol::Doh,
            ),
            (
                DnsProtocol::Dot,
                BackendType::SingBox,
                None,
                DnsProtocol::Dot,
            ),
            (
                DnsProtocol::Doq,
                BackendType::SingBox,
                None,
                DnsProtocol::Doq,
            ),
            (DnsProtocol::H3, BackendType::SingBox, None, DnsProtocol::H3),
            (DnsProtocol::Udp, BackendType::Xray, None, DnsProtocol::Udp),
            (DnsProtocol::Tcp, BackendType::Xray, None, DnsProtocol::Tcp),
            (DnsProtocol::Doh, BackendType::Xray, None, DnsProtocol::Doh),
            (
                DnsProtocol::Dot,
                BackendType::Xray,
                Some(DnsProtocol::Doh),
                DnsProtocol::Doh,
            ),
            (
                DnsProtocol::Doq,
                BackendType::Xray,
                Some(DnsProtocol::Doh),
                DnsProtocol::Doh,
            ),
            (
                DnsProtocol::H3,
                BackendType::Xray,
                Some(DnsProtocol::Doh),
                DnsProtocol::Doh,
            ),
            (DnsProtocol::Udp, BackendType::V2ray, None, DnsProtocol::Udp),
            (DnsProtocol::Tcp, BackendType::V2ray, None, DnsProtocol::Tcp),
            (DnsProtocol::Doh, BackendType::V2ray, None, DnsProtocol::Doh),
            (
                DnsProtocol::Dot,
                BackendType::V2ray,
                Some(DnsProtocol::Doh),
                DnsProtocol::Doh,
            ),
            (
                DnsProtocol::Doq,
                BackendType::V2ray,
                Some(DnsProtocol::Doh),
                DnsProtocol::Doh,
            ),
            (
                DnsProtocol::H3,
                BackendType::V2ray,
                Some(DnsProtocol::Doh),
                DnsProtocol::Doh,
            ),
        ];

        for (protocol, backend, expected_fallback, expected_effective) in cases {
            assert_eq!(
                protocol.fallback_protocol_for_backend(backend),
                expected_fallback,
                "fallback for {protocol:?} on {backend:?} should be {expected_fallback:?}"
            );
            assert_eq!(
                protocol.effective_for_backend(backend),
                expected_effective,
                "effective protocol for {protocol:?} on {backend:?} should be {expected_effective:?}"
            );
        }
    }

    #[test]
    fn test_dns_config_default() {
        let cfg = DnsConfig::default();
        assert!(!cfg.enabled);
        assert_eq!(cfg.strategy, DnsStrategy::PreferIpv4);
        assert_eq!(cfg.servers.len(), 2);
        assert_eq!(cfg.servers[0].tag, "remote");
        assert_eq!(cfg.servers[0].protocol, DnsProtocol::Doh);
        assert_eq!(cfg.servers[0].address, "1.1.1.1");
        assert_eq!(cfg.servers[0].detour.as_deref(), Some("proxy"));
        assert_eq!(cfg.servers[1].tag, "domestic");
        assert_eq!(cfg.servers[1].protocol, DnsProtocol::Udp);
        assert_eq!(cfg.servers[1].address, "223.5.5.5");
        assert_eq!(cfg.servers[1].detour.as_deref(), Some("direct"));
        assert!(cfg.rules.is_empty());
        assert!(!cfg.fakeip.enabled);
        assert!(!cfg.disable_cache);
        assert!(cfg.client_subnet.is_none());
        assert!(cfg.hosts.is_empty());
        assert!(!cfg.use_custom_rules);
    }

    #[test]
    fn test_dns_config_roundtrip() {
        let cfg = DnsConfig::default();
        let json = serde_json::to_string(&cfg).unwrap();
        let back: DnsConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn test_dns_config_roundtrip_with_all_fields() {
        let cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::Ipv6Only,
            servers: vec![DnsServerConfig {
                tag: "cloudflare".to_string(),
                protocol: DnsProtocol::Doq,
                address: "dns.adguard.com".to_string(),
                port: Some(784),
                detour: Some("proxy-out".to_string()),
            }],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::GeoSite {
                    category: "cn".to_string(),
                },
                server_tag: "cloudflare".to_string(),
            }],
            fakeip: FakeIpConfig {
                enabled: true,
                inet4_range: "198.18.0.0/16".to_string(),
                inet6_range: "fc00::/16".to_string(),
            },
            disable_cache: true,
            client_subnet: Some("203.0.113.1".to_string()),
            hosts: vec![HostOverride {
                domain: "example.com".to_string(),
                ip: "192.0.2.1".to_string(),
            }],
            use_custom_rules: true,
        };

        let json = serde_json::to_string(&cfg).unwrap();
        let back: DnsConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn test_backward_compat_migration_from_legacy() {
        let legacy_toml = r#"
enabled = true
remote = { protocol = "doh", address = "1.1.1.1" }
domestic = { protocol = "plain", address = "223.5.5.5" }
"#;

        let cfg: DnsConfig = toml::from_str(legacy_toml).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.servers.len(), 2);
        assert_eq!(cfg.servers[0].tag, "remote");
        assert_eq!(cfg.servers[0].protocol, DnsProtocol::Doh);
        assert_eq!(cfg.servers[0].address, "1.1.1.1");
        assert_eq!(cfg.servers[0].detour.as_deref(), Some("proxy"));
        assert_eq!(cfg.servers[1].tag, "domestic");
        assert_eq!(cfg.servers[1].protocol, DnsProtocol::Udp);
        assert_eq!(cfg.servers[1].address, "223.5.5.5");
        assert_eq!(cfg.servers[1].detour.as_deref(), Some("direct"));
    }

    #[test]
    fn test_dns_config_missing_enabled_defaults_false() {
        let toml_str = r#"
[[servers]]
tag = "cloudflare"
protocol = "doh"
address = "1.1.1.1"
"#;

        let cfg: DnsConfig = toml::from_str(toml_str).unwrap();
        assert!(!cfg.enabled);
        assert_eq!(cfg.servers.len(), 1);
    }

    #[test]
    fn test_dns_config_empty_servers_list_roundtrip() {
        let cfg = DnsConfig {
            enabled: true,
            servers: Vec::new(),
            ..DnsConfig::default()
        };

        let toml_str = toml::to_string(&cfg).unwrap();
        let back: DnsConfig = toml::from_str(&toml_str).unwrap();
        assert!(back.enabled);
        assert_eq!(back.servers.len(), 0);
    }

    #[test]
    fn test_dns_config_missing_servers_without_legacy_gets_defaults() {
        let toml_str = r#"
enabled = false
"#;

        let cfg: DnsConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(cfg.servers, DnsConfig::default().servers);
        assert_eq!(cfg.servers.len(), 2);
    }

    #[test]
    fn test_new_format_direct_load() {
        let new_toml = r#"
enabled = true
strategy = "ipv4_only"

[[servers]]
tag = "cloudflare"
protocol = "doh"
address = "1.1.1.1"

[[servers]]
tag = "google"
protocol = "doh"
address = "8.8.8.8"

[[rules]]
match_condition = { type = "geo_site", category = "cn" }
server_tag = "cloudflare"

[[rules]]
match_condition = { type = "domain_suffix", suffix = ".google.com" }
server_tag = "google"
"#;

        let cfg: DnsConfig = toml::from_str(new_toml).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.strategy, DnsStrategy::Ipv4Only);
        assert_eq!(cfg.servers.len(), 2);
        assert_eq!(cfg.servers[0].tag, "cloudflare");
        assert_eq!(cfg.servers[0].protocol, DnsProtocol::Doh);
        assert_eq!(cfg.servers[1].tag, "google");
        assert_eq!(cfg.servers.len(), 2);
        assert_eq!(cfg.rules.len(), 2);
        assert!(matches!(
            &cfg.rules[0].match_condition,
            DnsRuleMatch::GeoSite { category } if category == "cn"
        ));
        assert_eq!(cfg.rules[0].server_tag, "cloudflare");
        assert!(matches!(
            &cfg.rules[1].match_condition,
            DnsRuleMatch::DomainSuffix { suffix } if suffix == ".google.com"
        ));
        assert_eq!(cfg.rules[1].server_tag, "google");
    }

    #[test]
    fn test_dns_rule_match_domain_keyword_roundtrip() {
        let rule = DnsRule {
            match_condition: DnsRuleMatch::DomainKeyword {
                keyword: "sina".to_string(),
            },
            server_tag: "remote".to_string(),
        };
        let json = serde_json::to_string(&rule).unwrap();
        let back: DnsRule = serde_json::from_str(&json).unwrap();
        assert_eq!(rule, back);

        let wildcard = DnsRule {
            match_condition: DnsRuleMatch::DomainKeyword {
                keyword: "*.cn".to_string(),
            },
            server_tag: "remote".to_string(),
        };
        let json = serde_json::to_string(&wildcard).unwrap();
        let back: DnsRule = serde_json::from_str(&json).unwrap();
        assert_eq!(wildcard, back);
    }

    #[test]
    fn test_dns_rule_match_domain_full_roundtrip() {
        let rule = DnsRule {
            match_condition: DnsRuleMatch::DomainFull {
                domain: "example.com".to_string(),
            },
            server_tag: "remote".to_string(),
        };
        let json = serde_json::to_string(&rule).unwrap();
        let back: DnsRule = serde_json::from_str(&json).unwrap();
        assert_eq!(rule, back);
    }

    #[test]
    fn test_validate_no_servers_when_enabled() {
        let cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::default(),
            servers: Vec::new(),
            rules: Vec::new(),
            fakeip: FakeIpConfig {
                enabled: true,
                inet4_range: "198.18.0.0/15".to_string(),
                inet6_range: "fc00::/18".to_string(),
            },
            disable_cache: false,
            client_subnet: None,
            hosts: Vec::new(),
            use_custom_rules: false,
        };

        let result = cfg.validate();
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), DnsValidationError::NoServers));
    }

    #[test]
    fn test_validate_duplicate_server_tags() {
        let cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::default(),
            servers: vec![
                DnsServerConfig {
                    tag: "remote".to_string(),
                    protocol: DnsProtocol::Doh,
                    address: "1.1.1.1".to_string(),
                    port: None,
                    detour: None,
                },
                DnsServerConfig {
                    tag: "remote".to_string(),
                    protocol: DnsProtocol::Udp,
                    address: "223.5.5.5".to_string(),
                    port: None,
                    detour: None,
                },
            ],
            rules: Vec::new(),
            fakeip: FakeIpConfig::default(),
            disable_cache: false,
            client_subnet: None,
            hosts: Vec::new(),
            use_custom_rules: false,
        };

        let result = cfg.validate();
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            DnsValidationError::DuplicateServerTag(_)
        ));
    }

    #[test]
    fn validate_rejects_zero_port() {
        let cfg = DnsConfig {
            enabled: true,
            servers: vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Udp,
                address: "1.1.1.1".to_string(),
                port: Some(0),
                detour: None,
            }],
            ..Default::default()
        };

        assert_eq!(
            cfg.validate().unwrap_err(),
            DnsValidationError::InvalidServerPort("remote".to_string())
        );
    }

    #[test]
    fn validate_rejects_control_characters_in_dns_tags() {
        for tag in ["remote\ntag", "remote\0tag", "tag\x1b"] {
            let cfg = DnsConfig {
                enabled: true,
                servers: vec![DnsServerConfig {
                    tag: tag.to_string(),
                    protocol: DnsProtocol::Udp,
                    address: "1.1.1.1".to_string(),
                    port: None,
                    detour: None,
                }],
                ..Default::default()
            };
            assert_eq!(
                cfg.validate().unwrap_err(),
                DnsValidationError::ControlServerTag
            );
        }

        let cfg = DnsConfig {
            enabled: true,
            servers: vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Udp,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            }],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::GeoSite {
                    category: "cn".to_string(),
                },
                server_tag: "remote\nrule".to_string(),
            }],
            ..Default::default()
        };
        assert_eq!(
            cfg.validate().unwrap_err(),
            DnsValidationError::ControlServerTag
        );
    }

    #[test]
    fn dns_validation_errors_hide_raw_input_and_preserve_field() {
        let address = "https://alice:hunter2@doh.example/dns-query?token=topsecret";
        let cfg = DnsConfig {
            enabled: true,
            servers: vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: address.to_string(),
                port: None,
                detour: None,
            }],
            ..Default::default()
        };
        let err = cfg.validate().unwrap_err();
        assert!(matches!(err, DnsValidationError::InvalidServerAddress(_)));
        for text in [err.to_string(), format!("{err:?}")] {
            assert!(!text.contains("alice"), "{text}");
            assert!(!text.contains("hunter2"), "{text}");
            assert!(!text.contains("doh.example"), "{text}");
            assert!(!text.contains("topsecret"), "{text}");
        }
        assert!(err.to_string().contains("address"));
        assert!(format!("{err:?}").contains("InvalidServerAddress"));

        let port_cfg = DnsConfig {
            enabled: true,
            servers: vec![DnsServerConfig {
                tag: "secret-port-tag".to_string(),
                protocol: DnsProtocol::Udp,
                address: "1.1.1.1".to_string(),
                port: Some(0),
                detour: None,
            }],
            ..Default::default()
        };
        let port_err = port_cfg.validate().unwrap_err();
        assert_eq!(
            port_err,
            DnsValidationError::InvalidServerPort("secret-port-tag".to_string())
        );
        assert!(!port_err.to_string().contains("secret-port-tag"));
        assert!(!format!("{port_err:?}").contains("secret-port-tag"));
        assert!(port_err.to_string().contains("port"));

        let duplicate_cfg = DnsConfig {
            enabled: true,
            servers: vec![
                DnsServerConfig {
                    tag: "secret-duplicate-tag".to_string(),
                    protocol: DnsProtocol::Udp,
                    address: "1.1.1.1".to_string(),
                    port: None,
                    detour: None,
                },
                DnsServerConfig {
                    tag: "secret-duplicate-tag".to_string(),
                    protocol: DnsProtocol::Udp,
                    address: "8.8.8.8".to_string(),
                    port: None,
                    detour: None,
                },
            ],
            ..Default::default()
        };
        let duplicate_err = duplicate_cfg.validate().unwrap_err();
        assert!(!duplicate_err.to_string().contains("secret-duplicate-tag"));
        assert!(!format!("{duplicate_err:?}").contains("secret-duplicate-tag"));
        assert!(duplicate_err.to_string().contains("tag"));

        let reserved_cfg = DnsConfig {
            enabled: true,
            servers: vec![DnsServerConfig {
                tag: "hosts".to_string(),
                protocol: DnsProtocol::Udp,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            }],
            ..Default::default()
        };
        let reserved_err = reserved_cfg.validate().unwrap_err();
        assert_eq!(
            reserved_err,
            DnsValidationError::ReservedServerTag("hosts".to_string())
        );
        assert!(!reserved_err.to_string().contains("hosts"));
        assert!(!format!("{reserved_err:?}").contains("hosts"));
        assert!(reserved_err.to_string().contains("reserved"));

        let rule_cfg = DnsConfig {
            enabled: true,
            servers: vec![server("1.1.1.1", None)],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::GeoSite {
                    category: "cn".to_string(),
                },
                server_tag: "secret-rule-tag".to_string(),
            }],
            ..Default::default()
        };
        let rule_err = rule_cfg.validate().unwrap_err();
        assert!(!rule_err.to_string().contains("secret-rule-tag"));
        assert!(!format!("{rule_err:?}").contains("secret-rule-tag"));
        assert!(rule_err.to_string().contains("tag"));

        let rule_value_cfg = DnsConfig {
            enabled: true,
            servers: vec![server("1.1.1.1", None)],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::DomainFull {
                    domain: "*.secret-rule-value.example".to_string(),
                },
                server_tag: "domestic".to_string(),
            }],
            ..Default::default()
        };
        let rule_value_err = rule_value_cfg.validate().unwrap_err();
        assert!(!rule_value_err.to_string().contains("secret-rule-value"));
        assert!(!format!("{rule_value_err:?}").contains("secret-rule-value"));
        assert!(rule_value_err.to_string().contains("matcher"));

        let host_cfg = DnsConfig {
            enabled: true,
            servers: vec![server("1.1.1.1", None)],
            hosts: vec![HostOverride {
                domain: "secret-host.example".to_string(),
                ip: "secret-host-ip".to_string(),
            }],
            ..Default::default()
        };
        let host_err = host_cfg.validate().unwrap_err();
        assert!(!host_err.to_string().contains("secret-host"));
        assert!(!format!("{host_err:?}").contains("secret-host"));
        assert!(host_err.to_string().contains("host override"));

        let subnet_cfg = DnsConfig {
            enabled: true,
            servers: vec![server("1.1.1.1", None)],
            client_subnet: Some("secret-subnet".to_string()),
            ..Default::default()
        };
        let subnet_err = subnet_cfg.validate().unwrap_err();
        assert!(!subnet_err.to_string().contains("secret-subnet"));
        assert!(!format!("{subnet_err:?}").contains("secret-subnet"));
        assert!(subnet_err.to_string().contains("client_subnet"));

        let fakeip_cfg = DnsConfig {
            enabled: true,
            servers: vec![server("1.1.1.1", None)],
            fakeip: FakeIpConfig {
                enabled: true,
                inet4_range: "secret-inet4".to_string(),
                inet6_range: "fc00::/18".to_string(),
            },
            ..Default::default()
        };
        let fakeip_err = fakeip_cfg.validate().unwrap_err();
        assert!(!fakeip_err.to_string().contains("secret-inet4"));
        assert!(!format!("{fakeip_err:?}").contains("secret-inet4"));
        assert!(fakeip_err.to_string().contains("inet4_range"));
    }

    #[test]
    fn test_validate_rejects_invalid_server_address() {
        let cfg = DnsConfig {
            enabled: true,
            servers: vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Udp,
                address: "999.999.999.999".to_string(),
                port: None,
                detour: None,
            }],
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate().unwrap_err(),
            DnsValidationError::InvalidServerAddress(_)
        ));
    }

    #[test]
    fn test_validate_rejects_invalid_rules_and_hosts() {
        let server = DnsServerConfig {
            tag: "remote".to_string(),
            protocol: DnsProtocol::Udp,
            address: "1.1.1.1".to_string(),
            port: None,
            detour: None,
        };
        let bad_suffix = DnsConfig {
            enabled: true,
            servers: vec![server.clone()],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::DomainSuffix {
                    suffix: "bad_domain.com".to_string(),
                },
                server_tag: "remote".to_string(),
            }],
            ..Default::default()
        };
        assert!(matches!(
            bad_suffix.validate().unwrap_err(),
            DnsValidationError::InvalidRuleMatch(_)
        ));

        let wildcard_suffix = DnsConfig {
            enabled: true,
            servers: vec![server.clone()],
            rules: vec![
                DnsRule {
                    match_condition: DnsRuleMatch::DomainSuffix {
                        suffix: "*.example.com".to_string(),
                    },
                    server_tag: "remote".to_string(),
                },
                DnsRule {
                    match_condition: DnsRuleMatch::DomainSuffix {
                        suffix: "ru".to_string(),
                    },
                    server_tag: "remote".to_string(),
                },
            ],
            ..Default::default()
        };
        assert!(wildcard_suffix.validate().is_ok());

        let leading_dot_suffix = DnsConfig {
            enabled: true,
            servers: vec![server.clone()],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::DomainSuffix {
                    suffix: ".ru".to_string(),
                },
                server_tag: "remote".to_string(),
            }],
            ..Default::default()
        };
        assert!(leading_dot_suffix.validate().is_ok());

        let double_leading_dot_suffix = DnsConfig {
            enabled: true,
            servers: vec![server.clone()],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::DomainSuffix {
                    suffix: "..ru".to_string(),
                },
                server_tag: "remote".to_string(),
            }],
            ..Default::default()
        };
        assert!(matches!(
            double_leading_dot_suffix.validate().unwrap_err(),
            DnsValidationError::InvalidRuleMatch(_)
        ));

        let wildcard_full = DnsConfig {
            enabled: true,
            servers: vec![server.clone()],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::DomainFull {
                    domain: "*.example.com".to_string(),
                },
                server_tag: "remote".to_string(),
            }],
            ..Default::default()
        };
        assert!(matches!(
            wildcard_full.validate().unwrap_err(),
            DnsValidationError::InvalidRuleMatch(msg) if msg.contains("*.example.com")
        ));

        let bad_host = DnsConfig {
            enabled: true,
            servers: vec![server],
            hosts: vec![HostOverride {
                domain: "host.example.com".to_string(),
                ip: "not-an-ip".to_string(),
            }],
            ..Default::default()
        };
        assert!(matches!(
            bad_host.validate().unwrap_err(),
            DnsValidationError::InvalidHostOverride(_)
        ));
    }

    #[test]
    fn test_validate_rejects_reserved_server_tags() {
        for tag in ["hosts", "fakeip", "sys-dns-bootstrap", "tun-dns-fallback"] {
            let cfg = DnsConfig {
                enabled: true,
                servers: vec![DnsServerConfig {
                    tag: tag.to_string(),
                    protocol: DnsProtocol::Udp,
                    address: "1.1.1.1".to_string(),
                    port: None,
                    detour: None,
                }],
                ..Default::default()
            };
            assert!(matches!(
                cfg.validate().unwrap_err(),
                DnsValidationError::ReservedServerTag(reserved) if reserved == tag
            ));
        }
    }

    #[test]
    fn test_validate_fakeip_ranges_must_match_family() {
        let server = DnsServerConfig {
            tag: "remote".to_string(),
            protocol: DnsProtocol::Udp,
            address: "1.1.1.1".to_string(),
            port: None,
            detour: None,
        };
        let wrong_v4 = DnsConfig {
            enabled: true,
            servers: vec![server.clone()],
            fakeip: FakeIpConfig {
                enabled: true,
                inet4_range: "fc00::/18".to_string(),
                inet6_range: "fc00::/18".to_string(),
            },
            ..Default::default()
        };
        assert!(matches!(
            wrong_v4.validate().unwrap_err(),
            DnsValidationError::InvalidFakeIpCidr { field, .. } if field == "inet4_range"
        ));

        let wrong_v6 = DnsConfig {
            enabled: true,
            servers: vec![server],
            fakeip: FakeIpConfig {
                enabled: true,
                inet4_range: "198.18.0.0/15".to_string(),
                inet6_range: "198.18.0.0/15".to_string(),
            },
            ..Default::default()
        };
        assert!(matches!(
            wrong_v6.validate().unwrap_err(),
            DnsValidationError::InvalidFakeIpCidr { field, .. } if field == "inet6_range"
        ));
    }

    #[test]
    fn test_validate_tun_derived_fields_when_dns_disabled() {
        let bad_subnet = DnsConfig {
            enabled: false,
            client_subnet: Some("not-an-ip".to_string()),
            ..Default::default()
        };
        assert!(matches!(
            bad_subnet.validate_for_runtime(true).unwrap_err(),
            DnsValidationError::InvalidClientSubnet(_)
        ));
        assert!(bad_subnet.validate_for_runtime(false).is_ok());

        let bad_host = DnsConfig {
            enabled: false,
            hosts: vec![HostOverride {
                domain: "host.example.com".to_string(),
                ip: "not-an-ip".to_string(),
            }],
            ..Default::default()
        };
        assert!(matches!(
            bad_host.validate_for_runtime(true).unwrap_err(),
            DnsValidationError::InvalidHostOverride(_)
        ));
        assert!(bad_host.validate_for_runtime(false).is_ok());
    }

    #[test]
    fn test_validate_invalid_client_subnet() {
        let cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::default(),
            servers: vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            }],
            rules: Vec::new(),
            fakeip: FakeIpConfig::default(),
            disable_cache: false,
            client_subnet: Some("not-an-ip".to_string()),
            hosts: Vec::new(),
            use_custom_rules: false,
        };

        let result = cfg.validate();
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            DnsValidationError::InvalidClientSubnet(_)
        ));
    }

    #[test]
    fn test_validate_invalid_rule_server_tag() {
        let cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::default(),
            servers: vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            }],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::GeoSite {
                    category: "cn".to_string(),
                },
                server_tag: "nonexistent".to_string(),
            }],
            fakeip: FakeIpConfig::default(),
            disable_cache: false,
            client_subnet: None,
            hosts: Vec::new(),
            use_custom_rules: false,
        };

        let result = cfg.validate();
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            DnsValidationError::InvalidRuleServerTag(_)
        ));
    }

    #[test]
    fn test_validate_success() {
        let cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::default(),
            servers: vec![
                DnsServerConfig {
                    tag: "remote".to_string(),
                    protocol: DnsProtocol::Doh,
                    address: "1.1.1.1".to_string(),
                    port: None,
                    detour: None,
                },
                DnsServerConfig {
                    tag: "domestic".to_string(),
                    protocol: DnsProtocol::Udp,
                    address: "223.5.5.5".to_string(),
                    port: None,
                    detour: None,
                },
            ],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::GeoSite {
                    category: "cn".to_string(),
                },
                server_tag: "domestic".to_string(),
            }],
            fakeip: FakeIpConfig::default(),
            disable_cache: false,
            client_subnet: Some("203.0.113.1".to_string()),
            hosts: Vec::new(),
            use_custom_rules: false,
        };

        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn test_fakeip_config_default() {
        let cfg = FakeIpConfig::default();
        assert!(!cfg.enabled);
        assert_eq!(cfg.inet4_range, "198.18.0.0/15");
        assert_eq!(cfg.inet6_range, "fc00::/18");
    }

    #[test]
    fn test_dns_strategy_serialization() {
        let strategies = vec![
            DnsStrategy::PreferIpv4,
            DnsStrategy::PreferIpv6,
            DnsStrategy::Ipv4Only,
            DnsStrategy::Ipv6Only,
        ];

        for strategy in strategies {
            let json = serde_json::to_string(&strategy).unwrap();
            let back: DnsStrategy = serde_json::from_str(&json).unwrap();
            assert_eq!(strategy, back);
        }
    }

    #[test]
    fn test_builtin_dns_presets_count() {
        let presets = builtin_dns_presets();
        assert_eq!(presets.len(), 8);
    }

    #[test]
    fn test_apply_dns_preset_replaces_servers() {
        let preset = builtin_dns_presets()
            .iter()
            .find(|p| p.name == "Google")
            .unwrap()
            .clone();

        let mut cfg = DnsConfig::default();
        cfg.apply_dns_preset(&preset);

        assert_eq!(cfg.servers.len(), preset.servers.len());
        assert_eq!(cfg.servers[0].address, "8.8.8.8");
        assert_eq!(cfg.servers[1].address, "8.8.4.4");
    }

    #[test]
    fn test_apply_dns_preset_preserves_other_settings() {
        let preset = builtin_dns_presets().first().unwrap().clone();

        let mut cfg = DnsConfig {
            enabled: false,
            strategy: DnsStrategy::PreferIpv6,
            servers: vec![],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::GeoSite {
                    category: "cn".to_string(),
                },
                server_tag: "domestic".to_string(),
            }],
            fakeip: FakeIpConfig {
                enabled: true,
                inet4_range: "10.0.0.0/8".to_string(),
                inet6_range: "fd00::/8".to_string(),
            },
            disable_cache: true,
            client_subnet: Some("192.0.2.1".to_string()),
            hosts: vec![HostOverride {
                domain: "local".to_string(),
                ip: "127.0.0.1".to_string(),
            }],
            use_custom_rules: true,
        };

        let original_fakeip = cfg.fakeip.clone();
        let original_disable_cache = cfg.disable_cache;
        let original_client_subnet = cfg.client_subnet.clone();
        let original_hosts = cfg.hosts.clone();
        let original_use_custom_rules = cfg.use_custom_rules;

        cfg.apply_dns_preset(&preset);

        assert_eq!(cfg.rules.len(), 1, "rule with valid tag should be kept");
        assert_eq!(cfg.fakeip, original_fakeip);
        assert_eq!(cfg.disable_cache, original_disable_cache);
        assert_eq!(cfg.client_subnet, original_client_subnet);
        assert_eq!(cfg.hosts, original_hosts);
        assert_eq!(cfg.use_custom_rules, original_use_custom_rules);
    }

    #[test]
    fn test_apply_dns_preset_enables_dns() {
        let preset = builtin_dns_presets().first().unwrap().clone();

        let mut cfg = DnsConfig {
            enabled: false,
            strategy: DnsStrategy::default(),
            servers: vec![],
            rules: vec![],
            fakeip: FakeIpConfig::default(),
            disable_cache: false,
            client_subnet: None,
            hosts: vec![],
            use_custom_rules: false,
        };

        cfg.apply_dns_preset(&preset);

        assert!(cfg.enabled);
    }

    #[test]
    fn test_apply_dns_preset_clears_orphaned_rules() {
        let preset = builtin_dns_presets()
            .iter()
            .find(|p| p.name == "Google")
            .unwrap()
            .clone();

        let mut cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::default(),
            servers: vec![DnsServerConfig {
                tag: "old-server".to_string(),
                protocol: DnsProtocol::Udp,
                address: "1.2.3.4".to_string(),
                port: None,
                detour: None,
            }],
            rules: vec![DnsRule {
                match_condition: DnsRuleMatch::GeoSite {
                    category: "cn".to_string(),
                },
                server_tag: "old-server".to_string(),
            }],
            fakeip: FakeIpConfig::default(),
            disable_cache: false,
            client_subnet: None,
            hosts: vec![],
            use_custom_rules: true,
        };

        cfg.apply_dns_preset(&preset);

        assert!(cfg.validate().is_ok());
        assert!(
            cfg.rules.is_empty(),
            "rules referencing old tags should be removed"
        );
    }

    #[test]
    fn test_each_preset_has_valid_server_configs() {
        let presets = builtin_dns_presets();

        for preset in presets {
            assert!(!preset.servers.is_empty(), "{} has no servers", preset.name);
            assert!(
                preset.servers.len() >= 2,
                "{} has less than 2 servers",
                preset.name
            );

            let mut tags = std::collections::HashSet::new();
            for server in &preset.servers {
                assert!(
                    tags.insert(&server.tag),
                    "{} has duplicate server tag: {}",
                    preset.name,
                    server.tag
                );
                assert!(
                    !server.tag.is_empty(),
                    "{} has empty server tag",
                    preset.name
                );
            }

            assert_eq!(preset.strategy, DnsStrategy::PreferIpv4);
            assert_eq!(preset.servers[0].tag, "remote");
            assert_eq!(preset.servers[0].detour.as_deref(), Some("proxy"));
            assert_eq!(preset.servers[1].tag, "domestic");
            assert_eq!(preset.servers[1].detour.as_deref(), Some("direct"));
        }
    }

    #[test]
    fn test_validate_fakeip_valid_ipv4_cidr() {
        let cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::default(),
            servers: vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            }],
            rules: Vec::new(),
            fakeip: FakeIpConfig {
                enabled: true,
                inet4_range: "198.18.0.0/15".to_string(),
                inet6_range: "fc00::/18".to_string(),
            },
            disable_cache: false,
            client_subnet: None,
            hosts: Vec::new(),
            use_custom_rules: false,
        };

        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn test_validate_fakeip_invalid_ipv4_cidr() {
        let cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::default(),
            servers: vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            }],
            rules: Vec::new(),
            fakeip: FakeIpConfig {
                enabled: true,
                inet4_range: "not-a-cidr".to_string(),
                inet6_range: "fc00::/18".to_string(),
            },
            disable_cache: false,
            client_subnet: None,
            hosts: Vec::new(),
            use_custom_rules: false,
        };

        let result = cfg.validate();
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            DnsValidationError::InvalidFakeIpCidr { field, .. } if field == "inet4_range"
        ));
    }

    #[test]
    fn test_validate_fakeip_valid_ipv6_cidr() {
        let cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::default(),
            servers: vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            }],
            rules: Vec::new(),
            fakeip: FakeIpConfig {
                enabled: true,
                inet4_range: "198.18.0.0/15".to_string(),
                inet6_range: "fd00:dead:beef::/48".to_string(),
            },
            disable_cache: false,
            client_subnet: None,
            hosts: Vec::new(),
            use_custom_rules: false,
        };

        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn test_validate_fakeip_invalid_ipv6_cidr() {
        let cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::default(),
            servers: vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            }],
            rules: Vec::new(),
            fakeip: FakeIpConfig {
                enabled: true,
                inet4_range: "198.18.0.0/15".to_string(),
                inet6_range: "not-valid-ipv6".to_string(),
            },
            disable_cache: false,
            client_subnet: None,
            hosts: Vec::new(),
            use_custom_rules: false,
        };

        let result = cfg.validate();
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            DnsValidationError::InvalidFakeIpCidr { field, .. } if field == "inet6_range"
        ));
    }

    #[test]
    fn test_validate_fakeip_skipped_when_disabled() {
        let cfg = DnsConfig {
            enabled: true,
            strategy: DnsStrategy::default(),
            servers: vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            }],
            rules: Vec::new(),
            fakeip: FakeIpConfig {
                enabled: false,
                inet4_range: "not-a-cidr".to_string(),
                inet6_range: "not-valid-ipv6".to_string(),
            },
            disable_cache: false,
            client_subnet: None,
            hosts: Vec::new(),
            use_custom_rules: false,
        };

        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn validate_rejects_unknown_server_detour_and_redacts_it() {
        let cfg = DnsConfig {
            enabled: true,
            servers: vec![DnsServerConfig {
                tag: "secret-tag".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: Some("proxy-0".to_string()),
            }],
            ..Default::default()
        };
        let err = cfg.validate().unwrap_err();
        assert!(matches!(
            err,
            DnsValidationError::InvalidServerDetour { .. }
        ));
        for text in [err.to_string(), format!("{err:?}")] {
            assert!(!text.contains("secret-tag"), "{text}");
            assert!(!text.contains("proxy-0"), "{text}");
        }
    }
}
