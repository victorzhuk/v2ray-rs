mod antidpi;
mod dns;
mod imported_profile;
mod inline_domains;
mod manual_node;
mod presets;
mod proxy;
mod resolve;
mod routing;
mod settings;
mod subscription;
mod tun;
mod validation;

pub use antidpi::{
    AntiDpiConfig, DEFAULT_ANTIDPI_QUEUE, MAX_ANTIDPI_STRATEGIES, MAX_ANTIDPI_STRATEGY_LEN,
};
pub use dns::{
    AUTO_SPLIT_DOMESTIC_TAG, AUTO_SPLIT_REMOTE_TAG, DnsConfig, DnsProtocol, DnsProviderPreset,
    DnsRule, DnsRuleMatch, DnsServerConfig, DnsStrategy, DnsValidationError, FakeIpConfig,
    HostOverride, builtin_dns_presets,
};
pub use imported_profile::{ImportedProfile, resolve_effective_config, uses_imported_profile};
pub use inline_domains::normalize_inline_domains;
pub use manual_node::ManualNode;
pub use presets::{Preset, builtin_presets};
pub use proxy::{
    GrpcSettings, H2Settings, ProxyNode, ProxyNodeValidationError, ShadowsocksConfig, TlsSettings,
    TransportSettings, TrojanConfig, VlessConfig, VmessConfig, WsSettings, XhttpSettings,
};
pub use resolve::{
    AutoResolveStrategy, ConnectionMetadata, ConnectionNodeRef, EgressSample, LastSuccessMetadata,
    LatencySample, VerdictRecord,
};
pub use routing::{RoutingRule, RoutingRuleSet, RuleAction, RuleMatch};
pub use settings::{
    AppSettings, AppearanceSettings, BackendConfig, BackendLogLevel, BackendType,
    HealthCheckSettings, Language, LoggingSettings, RealDelayCapability, RealDelaySettings,
    ThemePreference,
};
pub use subscription::{Subscription, SubscriptionNode, SubscriptionSource};
pub use tun::{DnsHijackMode, TunConfig, TunStack};
pub use validation::{
    ProbeScheme, ProbeTarget, ValidationError, normalize_domain_suffix, parse_probe_target,
    validate_country_code, validate_dns_rule_match, validate_domain_full, validate_domain_keyword,
    validate_domain_pattern, validate_domain_suffix, validate_exclude_route,
    validate_geosite_category, validate_ip_cidr, validate_network_spec, validate_port_spec,
    validate_protocol_name, validate_rule_match, validate_test_url, validate_tun_interface_name,
};
