mod common;
pub mod dns_plan;
pub mod effective_dns;
mod probe;
mod redact;
pub(crate) mod singbox;
#[cfg(test)]
mod test_fixtures;
pub(crate) mod v2ray;
mod writer;
pub(crate) mod xray;

pub use dns_plan::{ResolvedDnsPlan, ResolvedDnsServer};
pub use redact::{REDACTED_CREDENTIAL, redact_json, secret_values};

pub use probe::{
    EGRESS_TAG_PREFIX, PROBE_TAG_PREFIX, ProbeConfigGenerator, SingboxProbeGenerator,
    V2rayProbeGenerator, XrayProbeGenerator, egress_inbound_ports, egress_tag,
    generate_clash_api_secret, pick_free_loopback_ports, probe_generator_for, probe_tag,
};
pub use singbox::SingboxGenerator;
pub use v2ray::V2rayGenerator;
pub use writer::{ConfigWriter, validate_runtime_inputs};
pub use xray::XRAY_TUN_FWMARK;
pub use xray::XrayGenerator;

use crate::models::{
    AppSettings, BackendType, DnsProtocol, DnsValidationError, ProxyNode, ProxyNodeValidationError,
    RoutingRule, ValidationError,
};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("no enabled proxy nodes")]
    NoNodes,
    #[error(transparent)]
    InvalidProxyNode(#[from] ProxyNodeValidationError),
    #[error(transparent)]
    InvalidDns(#[from] DnsValidationError),
    #[error("invalid tun config: {0}")]
    InvalidTun(#[from] ValidationError),
    #[error("invalid settings: {0}")]
    InvalidSettings(ValidationError),
    #[error("invalid routing rule: {0}")]
    InvalidRule(ValidationError),
    #[error("dns protocol {protocol:?} is not supported by backend {backend} for server '{tag}'")]
    UnsupportedDnsProtocol {
        backend: BackendType,
        protocol: DnsProtocol,
        tag: String,
    },
    #[error("transport not supported by backend {backend} for node '{node}'")]
    UnsupportedTransport { backend: BackendType, node: String },
    #[error("security {feature} not supported by backend {backend} for node '{node}'; use xray")]
    UnsupportedSecurity {
        backend: BackendType,
        node: String,
        feature: &'static str,
    },
    #[error(
        "node '{node}' disables certificate verification, which backend {backend} does not support; enable verification or use sing-box"
    )]
    UnsupportedTlsVerification { backend: BackendType, node: String },
    #[error("serialize config: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("write config: {0}")]
    Io(#[from] std::io::Error),
}

impl ConfigError {
    /// Actionable error text for a masked preview. Field names, backends, and
    /// fixed guidance stay visible; user-provided values stay out of the text.
    pub fn redacted_message(&self) -> String {
        match self {
            Self::NoNodes => "no enabled proxy nodes".to_string(),
            Self::InvalidProxyNode(err) => format!("invalid proxy node: {err}"),
            Self::InvalidDns(err) => {
                format!("invalid DNS configuration: {}", redacted_dns_error(err))
            }
            Self::InvalidTun(err) => {
                format!("invalid tun config: {}", redacted_validation_error(err))
            }
            Self::InvalidSettings(err) => {
                format!("invalid settings: {}", redacted_validation_error(err))
            }
            Self::InvalidRule(err) => {
                format!("invalid routing rule: {}", redacted_validation_error(err))
            }
            Self::UnsupportedDnsProtocol {
                backend, protocol, ..
            } => format!(
                "dns protocol {protocol:?} is not supported by backend {backend} for the selected server"
            ),
            Self::UnsupportedTransport { backend, .. } => {
                format!("transport not supported by backend {backend} for the selected node")
            }
            Self::UnsupportedSecurity {
                backend, feature, ..
            } => format!(
                "security {feature} not supported by backend {backend} for the selected node; use xray"
            ),
            Self::UnsupportedTlsVerification { backend, .. } => format!(
                "the selected node disables certificate verification, which backend {backend} does not support; enable verification or use sing-box"
            ),
            Self::Serialize(_) => "serialize config failed".to_string(),
            Self::Io(_) => "write config failed".to_string(),
        }
    }
}

fn redacted_validation_error(error: &ValidationError) -> String {
    match error {
        ValidationError::InvalidCountryCode(_) => "invalid country code".to_string(),
        ValidationError::InvalidIpCidr(_) => "invalid IP CIDR".to_string(),
        ValidationError::InvalidDomainPattern(_) => "invalid domain pattern".to_string(),
        ValidationError::InvalidDomainSuffix(_) => "invalid domain suffix".to_string(),
        ValidationError::InvalidDomainKeyword(_) => "invalid domain keyword".to_string(),
        ValidationError::WildcardDomainKeyword(_) => {
            "invalid domain keyword: a keyword is a plain substring and cannot contain '*'; use the Domain rule type for wildcard suffixes like '*.example.com'".to_string()
        }
        ValidationError::WildcardDomainFull(_) => {
            "invalid full domain: full-domain rules match an exact host and cannot contain '*', use Domain or Domain Suffix instead".to_string()
        }
        ValidationError::InvalidGeoSiteCategory(_) => "invalid geosite category".to_string(),
        ValidationError::InvalidProtocolName(_) => "invalid protocol name".to_string(),
        ValidationError::InvalidPortSpec(_) => "invalid port spec".to_string(),
        ValidationError::InvalidNetworkSpec(_) => "invalid network spec".to_string(),
        ValidationError::IndexOutOfBounds(index) => format!("index out of bounds: {index}"),
        ValidationError::DuplicateRuleId(_) => "duplicate routing rule id".to_string(),
        ValidationError::InvalidListenAddress(_) => "invalid listen address".to_string(),
        ValidationError::InvalidProxyPort(port) => {
            format!("proxy port must be between 1 and 65535: {port}")
        }
        ValidationError::DuplicateProxyPort(port) => {
            format!("socks_port and http_port must differ (both {port})")
        }
        ValidationError::InvalidTcpKeepalive(value) => format!(
            "tcp_keepalive_secs must be between 0 and {}, got {value}",
            AppSettings::MAX_TCP_KEEPALIVE_SECS
        ),
        ValidationError::InvalidTestUrl(_) => {
            "invalid test URL: must be an http:// or https:// URL without credentials, fragment, or control characters".to_string()
        }
        ValidationError::InvalidTunInterface(_) => "invalid tun interface name".to_string(),
        ValidationError::InvalidTunMtu(mtu) => {
            format!("invalid tun mtu: {mtu} (must be 576-9000)")
        }
        ValidationError::TooManyExcludedRoutes(count) => {
            format!("too many excluded routes: {count} (at most 256)")
        }
        ValidationError::TooManyExcludedProcesses(count) => {
            format!("too many excluded processes: {count} (at most 256)")
        }
        ValidationError::TooManyExcludedDomains(count) => {
            format!("too many excluded domains: {count} (at most 256)")
        }
        ValidationError::ExcludeRouteCoversAll(_) => "excluded route covers every address".to_string(),
        ValidationError::InvalidTunAddressFamily {
            field, expected, ..
        } => format!("invalid tun address family: {field} must be an {expected} CIDR"),
        ValidationError::InvalidProcessName(_) => "invalid process name".to_string(),
        ValidationError::InvalidAntiDpiConfig(_) => "invalid anti-DPI configuration".to_string(),
    }
}

fn redacted_dns_error(error: &DnsValidationError) -> String {
    match error {
        DnsValidationError::NoServers => "dns enabled but no servers configured".to_string(),
        DnsValidationError::DuplicateServerTag(_) => "duplicate server tag".to_string(),
        DnsValidationError::EmptyServerTag => "empty DNS server tag".to_string(),
        DnsValidationError::ControlServerTag => {
            "DNS server tag contains control characters".to_string()
        }
        DnsValidationError::ReservedServerTag(_) => {
            "DNS server tag is reserved for generated entries".to_string()
        }
        DnsValidationError::InvalidServerAddress(_) => "invalid DNS server address".to_string(),
        DnsValidationError::InvalidServerPort(_) => {
            "invalid DNS server port; port must be non-zero".to_string()
        }
        DnsValidationError::InvalidServerDetour { .. } => {
            "invalid DNS server detour (allowed: direct, proxy)".to_string()
        }
        DnsValidationError::InvalidRuleMatch(_) => "invalid DNS rule matcher".to_string(),
        DnsValidationError::InvalidHostOverride(_) => "invalid DNS host override".to_string(),
        DnsValidationError::InvalidClientSubnet(_) => {
            "invalid client_subnet IP address".to_string()
        }
        DnsValidationError::InvalidRuleServerTag(_) => {
            "DNS rule references a non-existent server tag".to_string()
        }
        DnsValidationError::InvalidFakeIpCidr { field, .. } => {
            format!("invalid FakeIP CIDR for {field}")
        }
    }
}

pub trait ConfigGenerator {
    fn generate(
        &self,
        nodes: &ResolvedNodeSet<'_>,
        rules: &[RoutingRule],
        settings: &AppSettings,
    ) -> Result<serde_json::Value, ConfigError>;
}

/// The typed node set a config generator accepts: one connected node plus every
/// additional node a routing rule can select as its detour.
#[derive(Debug, Clone, Copy)]
pub struct ResolvedNodeSet<'a> {
    pub primary: &'a ProxyNode,
    pub detour_nodes: &'a [ProxyNode],
}

impl<'a> ResolvedNodeSet<'a> {
    pub fn new(primary: &'a ProxyNode, detour_nodes: &'a [ProxyNode]) -> Self {
        Self {
            primary,
            detour_nodes,
        }
    }

    /// Splits a positional node slice in the established order: the connected
    /// node first, every detour node after it.
    pub fn from_nodes(nodes: &'a [ProxyNode]) -> Result<Self, ConfigError> {
        let (primary, detour_nodes) = nodes.split_first().ok_or(ConfigError::NoNodes)?;
        Ok(Self {
            primary,
            detour_nodes,
        })
    }

    /// Materializes the positional slice the generator internals still build
    /// their outbound tags from.
    pub fn to_vec(&self) -> Vec<ProxyNode> {
        let mut nodes = Vec::with_capacity(1 + self.detour_nodes.len());
        nodes.push(self.primary.clone());
        nodes.extend_from_slice(self.detour_nodes);
        nodes
    }
}

pub fn generator_for(backend: BackendType) -> Box<dyn ConfigGenerator> {
    match backend {
        BackendType::V2ray => Box::new(V2rayGenerator),
        BackendType::Xray => Box::new(XrayGenerator),
        BackendType::SingBox => Box::new(SingboxGenerator),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::SubscriptionNode;
    use test_fixtures::fixtures::{ss_node, vmess_node};

    #[test]
    fn v2ray_family_keepalive_applies_to_dialing_outbounds() {
        let primary = ss_node();
        let detours = [vmess_node()];
        let nodes = ResolvedNodeSet::new(&primary, &detours);

        for (backend, tun, idle, interval, protocols) in [
            (BackendType::V2ray, false, 60, 20, 4),
            (BackendType::V2ray, true, 10, 5, 4),
            (BackendType::V2ray, false, 0, 0, 4),
            (BackendType::Xray, false, 30, 10, 4),
            (BackendType::Xray, true, 30, 10, 5),
            (BackendType::Xray, false, 0, 0, 4),
            (BackendType::Xray, true, 0, 0, 5),
        ] {
            let mut settings = AppSettings {
                tcp_keepalive_secs: idle,
                ..Default::default()
            };
            settings.tun.enabled = tun;
            let config = generator_for(backend)
                .generate(&nodes, &[], &settings)
                .unwrap();
            let outbounds = config["outbounds"].as_array().unwrap();
            assert_eq!(outbounds.len(), protocols);
            assert_eq!(outbounds[0]["protocol"], "shadowsocks");
            assert_eq!(outbounds[1]["protocol"], "vmess");
            assert_eq!(outbounds[2]["protocol"], "freedom");
            assert_eq!(outbounds[3]["protocol"], "blackhole");
            let xray_tun = backend == BackendType::Xray && tun;
            if xray_tun {
                assert_eq!(outbounds[4]["protocol"], "dns");
            }
            for (index, outbound) in outbounds.iter().enumerate() {
                let sockopt = &outbound["streamSettings"]["sockopt"];
                if index >= 3 {
                    assert!(sockopt.is_null(), "{outbound}");
                    continue;
                }
                if idle == 0 {
                    assert!(sockopt.get("tcpKeepAliveIdle").is_none());
                    assert!(sockopt.get("tcpKeepAliveInterval").is_none());
                } else {
                    assert_eq!(sockopt["tcpKeepAliveIdle"], idle, "{outbound}");
                    assert_eq!(sockopt["tcpKeepAliveInterval"], interval, "{outbound}");
                }
                if xray_tun {
                    assert_eq!(sockopt["mark"], XRAY_TUN_FWMARK);
                    assert_eq!(sockopt["domainStrategy"], "UseIPv4");
                } else {
                    assert!(sockopt.get("mark").is_none());
                    assert!(sockopt.get("domainStrategy").is_none());
                }
            }
        }
    }

    #[test]
    fn probe_configs_omit_outbound_keepalive() {
        let node = SubscriptionNode::new(ss_node());
        for backend in [BackendType::V2ray, BackendType::Xray, BackendType::SingBox] {
            let config = probe_generator_for(backend).unwrap().generate(
                &[&node],
                16_000,
                "https://example.com/",
                1_000,
                &[16_001],
            );
            let outbounds = config["outbounds"].as_array().unwrap();
            assert!(
                outbounds
                    .iter()
                    .any(|outbound| outbound["tag"] == probe_tag(0))
            );
            for outbound in outbounds {
                let sockopt = &outbound["streamSettings"]["sockopt"];
                assert!(sockopt.get("tcpKeepAliveIdle").is_none());
                assert!(sockopt.get("tcpKeepAliveInterval").is_none());
                assert!(outbound.get("tcp_keep_alive").is_none());
                assert!(outbound.get("tcp_keep_alive_interval").is_none());
                assert!(outbound.get("disable_tcp_keep_alive").is_none());
            }
        }
    }
}
