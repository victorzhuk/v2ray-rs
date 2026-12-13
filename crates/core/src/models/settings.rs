use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize};

use crate::models::{
    AntiDpiConfig, AutoResolveStrategy, DnsConfig, DnsStrategy, LastSuccessMetadata, TunConfig,
    ValidationError, validate_test_url,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendType {
    V2ray,
    Xray,
    SingBox,
}

impl fmt::Display for BackendType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackendType::V2ray => f.write_str("v2ray"),
            BackendType::Xray => f.write_str("xray"),
            BackendType::SingBox => f.write_str("sing-box"),
        }
    }
}

impl BackendType {
    pub fn to_index(self) -> u32 {
        match self {
            BackendType::V2ray => 0,
            BackendType::Xray => 1,
            BackendType::SingBox => 2,
        }
    }

    pub fn from_index(index: u32) -> Option<Self> {
        match index {
            0 => Some(BackendType::V2ray),
            1 => Some(BackendType::Xray),
            2 => Some(BackendType::SingBox),
            _ => None,
        }
    }

    /// Whether this backend can perform a Real Delay probe.
    ///
    /// sing-box uses its Clash API; xray and v2ray use their ObservatoryService
    /// over gRPC. All three backends have probe config generators registered.
    #[must_use]
    pub fn supports_real_delay(self) -> bool {
        true // All supported backends have probe generators
    }

    /// Returns the default Real Delay capability state for this backend type.
    ///
    /// For xray and v2ray, capability is checked on first run (PotentiallySupported).
    /// For sing-box, we assume support (Supported) as it uses the standard Clash API.
    #[must_use]
    pub const fn default_real_delay_capability(self) -> RealDelayCapability {
        match self {
            BackendType::V2ray | BackendType::Xray => RealDelayCapability::PotentiallySupported {
                requirement: "ObservatoryService",
            },
            BackendType::SingBox => RealDelayCapability::Supported,
        }
    }
}

/// Runtime capability state for Real Delay, tracked per-session.
///
/// This is runtime-only state, not persisted to disk. It tracks whether
/// the backend actually supports the required probe surface (ObservatoryService
/// for xray/v2ray, Clash API for sing-box).
#[derive(Debug, Clone, PartialEq)]
pub enum RealDelayCapability {
    /// Backend type supports Real Delay in principle; capability will be checked on first run.
    PotentiallySupported { requirement: &'static str },
    /// A previous run confirmed the backend has the required probe surface.
    Supported,
    /// A previous run found the backend lacks the required probe surface.
    Unsupported { reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackendConfig {
    pub backend_type: BackendType,
    pub binary_path: Option<PathBuf>,
    pub config_output_dir: Option<PathBuf>,
}

impl Default for BackendConfig {
    fn default() -> Self {
        Self {
            backend_type: BackendType::Xray,
            binary_path: None,
            config_output_dir: None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    English,
    Russian,
}

/// User preferences for the on-demand Real Delay latency probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RealDelaySettings {
    pub enabled: bool,
    pub test_url: String,
    pub timeout_ms: u32,
    pub use_for_lowest_latency: bool,
}

pub fn default_real_delay_test_url() -> String {
    "https://www.gstatic.com/generate_204".to_string()
}

impl Default for RealDelaySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            test_url: default_real_delay_test_url(),
            timeout_ms: 5000,
            use_for_lowest_latency: false,
        }
    }
}

/// User preferences for the active-connection health check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthCheckSettings {
    pub enabled: bool,
    pub failover: bool,
}

impl Default for HealthCheckSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            failover: false,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendLogLevel {
    Error,
    #[default]
    Warning,
    Info,
    Debug,
}

impl BackendLogLevel {
    pub const ALL: [BackendLogLevel; 4] = [
        BackendLogLevel::Error,
        BackendLogLevel::Warning,
        BackendLogLevel::Info,
        BackendLogLevel::Debug,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            BackendLogLevel::Error => "error",
            BackendLogLevel::Warning => "warning",
            BackendLogLevel::Info => "info",
            BackendLogLevel::Debug => "debug",
        }
    }

    /// sing-box spells the warning level `warn`.
    pub const fn singbox_level(self) -> &'static str {
        match self {
            BackendLogLevel::Warning => "warn",
            other => other.as_str(),
        }
    }
}

/// UI color-scheme preference.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub const ALL: [ThemePreference; 3] = [
        ThemePreference::System,
        ThemePreference::Light,
        ThemePreference::Dark,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            ThemePreference::System => "system",
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

/// Appearance and future custom-theme selection stored in `settings.toml`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    pub theme_mode: ThemePreference,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dark_theme: Option<String>,
}

/// Backend log verbosity and per-connection access logging.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingSettings {
    pub backend_level: BackendLogLevel,
    pub connection_log: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    pub version: u32,
    pub backend: BackendConfig,
    pub socks_port: u16,
    pub http_port: u16,
    #[serde(default = "default_listen_address")]
    pub listen_address: String,
    #[serde(default = "default_idle_timeout_secs")]
    pub idle_timeout_secs: u32,
    /// Interval between WebSocket Ping frames on ws outbounds, in seconds. `0`
    /// leaves xray at its default of sending none. Only reaches the transport,
    /// so it holds middleboxes open but does not feed the far end's idle timer.
    #[serde(default)]
    pub ws_heartbeat_secs: u32,
    #[serde(default = "default_tcp_keepalive_secs")]
    pub tcp_keepalive_secs: u32,
    #[serde(default, deserialize_with = "deserialize_auto_resolve_strategy")]
    pub auto_resolve_strategy: AutoResolveStrategy,
    #[serde(default)]
    pub last_success: Option<LastSuccessMetadata>,
    pub auto_update_subscriptions: bool,
    pub subscription_update_interval_secs: u64,
    pub auto_update_geodata: bool,
    pub geodata_update_interval_secs: u64,
    pub language: Language,
    pub minimize_to_tray: bool,
    pub notifications_enabled: bool,
    pub onboarding_complete: bool,
    #[serde(default)]
    pub dns: DnsConfig,
    #[serde(default)]
    pub tun: TunConfig,
    #[serde(default)]
    pub real_delay: RealDelaySettings,
    #[serde(default)]
    pub health_check: HealthCheckSettings,
    #[serde(default)]
    pub logging: LoggingSettings,
    #[serde(default)]
    pub antidpi: AntiDpiConfig,
    #[serde(default)]
    pub appearance: AppearanceSettings,
}

pub fn default_listen_address() -> String {
    "127.0.0.1".to_string()
}

pub fn default_idle_timeout_secs() -> u32 {
    600
}

fn default_tcp_keepalive_secs() -> u32 {
    30
}

impl AppSettings {
    /// Linux MAX_TCP_KEEPIDLE, in seconds.
    pub const MAX_TCP_KEEPALIVE_SECS: u32 = 32_767;

    pub fn validate_tcp_keepalive(&self) -> Result<(), ValidationError> {
        if self.tcp_keepalive_secs > Self::MAX_TCP_KEEPALIVE_SECS {
            return Err(ValidationError::InvalidTcpKeepalive(
                self.tcp_keepalive_secs,
            ));
        }
        Ok(())
    }

    /// Validates a listen-address string: must be a parseable IPv4 or IPv6 literal.
    /// Hostnames and empty strings are rejected.
    pub fn validate_listen_address(addr: &str) -> Result<(), ValidationError> {
        if addr.is_empty() {
            return Err(ValidationError::InvalidListenAddress(addr.to_string()));
        }
        IpAddr::from_str(addr)
            .map(|_| ())
            .map_err(|_| ValidationError::InvalidListenAddress(addr.to_string()))
    }

    /// Address a local client connects to for a port bound on `listen_address`.
    /// An unspecified bind address maps to the loopback of its family; an
    /// unparsable one falls back to IPv4 loopback.
    pub fn local_endpoint(&self, port: u16) -> SocketAddr {
        let ip = match IpAddr::from_str(&self.listen_address) {
            Ok(IpAddr::V4(v4)) if v4.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            Ok(IpAddr::V6(v6)) if v6.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
            Ok(ip) => ip,
            Err(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
        };
        SocketAddr::new(ip, port)
    }

    /// Validates a Real Delay test URL: must be a syntactically valid
    /// `http://` or `https://` URL. Other schemes are rejected.
    pub fn validate_real_delay_url(url: &str) -> Result<(), ValidationError> {
        validate_test_url(url)
    }

    /// Rejects proxy ports the backend cannot bind or would bind twice.
    pub fn validate_proxy_ports(&self) -> Result<(), ValidationError> {
        for port in [self.socks_port, self.http_port] {
            if port == 0 {
                return Err(ValidationError::InvalidProxyPort(port));
            }
        }
        if self.socks_port == self.http_port {
            return Err(ValidationError::DuplicateProxyPort(self.socks_port));
        }
        Ok(())
    }

    /// Resolution family used by generated configs. A TUN session with no IPv6
    /// tunnel address resolves IPv4 only: an AAAA answer selects an egress the
    /// tunnel cannot carry, and destinations geo-block on that egress family.
    /// An explicit `tun.address_v6` keeps the configured policy.
    pub fn effective_dns_strategy(&self) -> DnsStrategy {
        if self.tun.enabled && self.tun.address_v6.is_none() {
            DnsStrategy::Ipv4Only
        } else {
            self.dns.strategy
        }
    }
}

fn deserialize_auto_resolve_strategy<'de, D>(
    deserializer: D,
) -> Result<AutoResolveStrategy, D::Error>
where
    D: Deserializer<'de>,
{
    let s = String::deserialize(deserializer)?;
    match s.as_str() {
        "list-order" => Ok(AutoResolveStrategy::ListOrder),
        "lowest-latency" => Ok(AutoResolveStrategy::LowestLatency),
        "random" => Ok(AutoResolveStrategy::Random),
        "last-successful" | "geo-aware" => Ok(AutoResolveStrategy::LastSuccessful),
        other => Err(serde::de::Error::unknown_variant(
            other,
            &["list-order", "lowest-latency", "random", "last-successful"],
        )),
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            version: 1,
            backend: BackendConfig::default(),
            socks_port: 1080,
            http_port: 1081,
            listen_address: default_listen_address(),
            idle_timeout_secs: default_idle_timeout_secs(),
            ws_heartbeat_secs: 0,
            tcp_keepalive_secs: default_tcp_keepalive_secs(),
            auto_resolve_strategy: AutoResolveStrategy::default(),
            last_success: None,
            auto_update_subscriptions: true,
            subscription_update_interval_secs: 86400,
            auto_update_geodata: true,
            geodata_update_interval_secs: 604800,
            language: Language::English,
            minimize_to_tray: true,
            notifications_enabled: true,
            onboarding_complete: false,
            dns: DnsConfig::default(),
            tun: TunConfig::default(),
            real_delay: RealDelaySettings::default(),
            health_check: HealthCheckSettings::default(),
            logging: LoggingSettings::default(),
            antidpi: AntiDpiConfig::default(),
            appearance: AppearanceSettings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_settings() {
        let settings = AppSettings::default();
        assert_eq!(settings.socks_port, 1080);
        assert_eq!(settings.http_port, 1081);
        assert_eq!(
            settings.auto_resolve_strategy,
            AutoResolveStrategy::ListOrder
        );
        assert_eq!(settings.language, Language::English);
        assert_eq!(settings.appearance.theme_mode, ThemePreference::System);
        assert_eq!(settings.appearance.light_theme, None);
        assert_eq!(settings.appearance.dark_theme, None);
        assert_eq!(settings.version, 1);
        assert!(settings.auto_update_subscriptions);
        assert!(settings.minimize_to_tray);
        assert!(!settings.onboarding_complete);
    }

    #[test]
    fn test_appearance_settings_toml_roundtrip_and_default() {
        let mut settings = AppSettings::default();
        settings.appearance.theme_mode = ThemePreference::Dark;
        settings.appearance.dark_theme = Some("Catppuccin Mocha".to_string());
        let encoded = toml::to_string(&settings).expect("serialize settings");
        let decoded: AppSettings = toml::from_str(&encoded).expect("deserialize settings");
        assert_eq!(decoded.appearance.theme_mode, ThemePreference::Dark);
        assert_eq!(
            decoded.appearance.dark_theme.as_deref(),
            Some("Catppuccin Mocha")
        );
        assert_eq!(decoded.appearance.light_theme, None);

        // Older settings.toml without [appearance] defaults cleanly to System.
        let without_appearance: String = encoded
            .split("[appearance]")
            .next()
            .expect("prefix before [appearance]")
            .to_string();
        let legacy: AppSettings =
            toml::from_str(&without_appearance).expect("deserialize legacy settings");
        assert_eq!(legacy.appearance, AppearanceSettings::default());
    }

    #[test]
    fn test_default_backend() {
        let backend = BackendConfig::default();
        assert_eq!(backend.backend_type, BackendType::Xray);
        assert!(backend.binary_path.is_none());
        assert!(backend.config_output_dir.is_none());
    }

    #[test]
    fn effective_dns_strategy_follows_tun_address_v6() {
        let mut settings = AppSettings::default();
        settings.dns.strategy = DnsStrategy::PreferIpv6;
        assert_eq!(settings.effective_dns_strategy(), DnsStrategy::PreferIpv6);

        settings.tun.enabled = true;
        assert_eq!(settings.effective_dns_strategy(), DnsStrategy::Ipv4Only);

        settings.tun.address_v6 = Some("fd12::1/126".to_string());
        assert_eq!(settings.effective_dns_strategy(), DnsStrategy::PreferIpv6);

        settings.dns.strategy = DnsStrategy::Ipv4Only;
        assert_eq!(settings.effective_dns_strategy(), DnsStrategy::Ipv4Only);
    }

    #[test]
    fn test_settings_toml_roundtrip() {
        let settings = AppSettings::default();
        let toml_str = toml::to_string(&settings).unwrap();
        let deserialized: AppSettings = toml::from_str(&toml_str).unwrap();
        assert_eq!(settings, deserialized);
    }

    #[test]
    fn test_legacy_settings_toml_missing_tcp_keepalive_defaults_to_30() {
        let mut settings = toml::Table::try_from(AppSettings::default()).unwrap();
        assert!(settings.remove("tcp_keepalive_secs").is_some());

        let deserialized: AppSettings = toml::from_str(&settings.to_string()).unwrap();
        assert_eq!(deserialized.tcp_keepalive_secs, 30);
    }

    #[test]
    fn test_tcp_keepalive_settings_toml_roundtrip() {
        for secs in [0, 45, 600, 601, AppSettings::MAX_TCP_KEEPALIVE_SECS] {
            let settings = AppSettings {
                tcp_keepalive_secs: secs,
                ..AppSettings::default()
            };
            let serialized = toml::to_string(&settings).unwrap();
            let deserialized: AppSettings = toml::from_str(&serialized).unwrap();
            assert_eq!(deserialized.tcp_keepalive_secs, secs);
        }
    }

    #[test]
    fn test_settings_json_roundtrip() {
        let settings = AppSettings::default();
        let json = serde_json::to_string(&settings).unwrap();
        let deserialized: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(settings, deserialized);
    }

    #[test]
    fn test_default_listen_address() {
        let settings = AppSettings::default();
        assert_eq!(settings.listen_address, "127.0.0.1");
    }

    #[test]
    fn test_legacy_settings_toml_missing_listen_address_defaults_to_loopback() {
        let toml_str = "version = 1\nsocks_port = 1080\nhttp_port = 1081\nauto_update_subscriptions = true\nsubscription_update_interval_secs = 86400\nauto_update_geodata = true\ngeodata_update_interval_secs = 604800\nlanguage = \"english\"\nminimize_to_tray = true\nnotifications_enabled = true\nonboarding_complete = false\n[backend]\nbackend_type = \"xray\"\n[dns]\nenabled = false\n";
        let settings: AppSettings = toml::from_str(toml_str).unwrap();
        assert_eq!(settings.listen_address, "127.0.0.1");
    }

    #[test]
    fn test_listen_address_round_trip() {
        let settings = AppSettings {
            listen_address: "0.0.0.0".to_string(),
            ..AppSettings::default()
        };
        let toml_str = toml::to_string(&settings).unwrap();
        let deserialized: AppSettings = toml::from_str(&toml_str).unwrap();
        assert_eq!(deserialized.listen_address, "0.0.0.0");
        assert_eq!(settings, deserialized);
    }

    #[test]
    fn test_validate_listen_address() {
        let valid = ["127.0.0.1", "0.0.0.0", "::", "::1", "192.168.1.10"];
        for addr in valid {
            assert!(
                AppSettings::validate_listen_address(addr).is_ok(),
                "expected {addr} to be valid"
            );
        }

        let invalid = ["", "localhost", "not-an-ip"];
        for addr in invalid {
            let result = AppSettings::validate_listen_address(addr);
            assert!(result.is_err(), "expected {addr} to be invalid");
            assert!(matches!(
                result,
                Err(ValidationError::InvalidListenAddress(_))
            ));
        }
    }

    #[test]
    fn local_endpoint_maps_unspecified_to_loopback() {
        let cases = [
            ("127.0.0.1", "127.0.0.1:1080"),
            ("0.0.0.0", "127.0.0.1:1080"),
            ("::", "[::1]:1080"),
            ("192.168.1.10", "192.168.1.10:1080"),
            ("localhost", "127.0.0.1:1080"),
        ];
        for (listen, want) in cases {
            let settings = AppSettings {
                listen_address: listen.to_string(),
                ..AppSettings::default()
            };
            assert_eq!(
                settings.local_endpoint(1080),
                want.parse::<SocketAddr>().unwrap(),
                "listen_address {listen}"
            );
        }
    }

    #[test]
    fn test_default_real_delay_settings() {
        let settings = AppSettings::default();
        assert!(settings.real_delay.enabled);
        assert_eq!(
            settings.real_delay.test_url,
            "https://www.gstatic.com/generate_204"
        );
        assert_eq!(settings.real_delay.timeout_ms, 5000);
        assert!(!settings.real_delay.use_for_lowest_latency);
    }

    #[test]
    fn test_legacy_settings_toml_missing_real_delay_defaults() {
        let toml_str = "version = 1\nsocks_port = 1080\nhttp_port = 1081\nauto_update_subscriptions = true\nsubscription_update_interval_secs = 86400\nauto_update_geodata = true\ngeodata_update_interval_secs = 604800\nlanguage = \"english\"\nminimize_to_tray = true\nnotifications_enabled = true\nonboarding_complete = false\n[backend]\nbackend_type = \"xray\"\n[dns]\nenabled = false\n";
        let settings: AppSettings = toml::from_str(toml_str).unwrap();
        assert!(settings.real_delay.enabled);
        assert_eq!(
            settings.real_delay.test_url,
            "https://www.gstatic.com/generate_204"
        );
        assert_eq!(settings.real_delay.timeout_ms, 5000);
        assert!(!settings.real_delay.use_for_lowest_latency);
    }

    #[test]
    fn test_real_delay_settings_round_trip() {
        let settings = AppSettings {
            real_delay: RealDelaySettings {
                enabled: true,
                test_url: "https://cp.cloudflare.com/generate_204".to_string(),
                timeout_ms: 3000,
                use_for_lowest_latency: true,
            },
            ..AppSettings::default()
        };
        let toml_str = toml::to_string(&settings).unwrap();
        let deserialized: AppSettings = toml::from_str(&toml_str).unwrap();
        assert_eq!(deserialized.real_delay, settings.real_delay);
        assert_eq!(settings, deserialized);
    }

    #[test]
    fn test_legacy_settings_toml_missing_health_check_defaults() {
        let toml_str = "version = 1\nsocks_port = 1080\nhttp_port = 1081\nauto_update_subscriptions = true\nsubscription_update_interval_secs = 86400\nauto_update_geodata = true\ngeodata_update_interval_secs = 604800\nlanguage = \"english\"\nminimize_to_tray = true\nnotifications_enabled = true\nonboarding_complete = false\n[backend]\nbackend_type = \"xray\"\n[dns]\nenabled = false\n";
        let settings: AppSettings = toml::from_str(toml_str).unwrap();
        assert!(settings.health_check.enabled);
        assert!(!settings.health_check.failover);
    }

    #[test]
    fn test_health_check_settings_round_trip() {
        let settings = AppSettings {
            health_check: HealthCheckSettings {
                enabled: false,
                failover: true,
            },
            ..AppSettings::default()
        };
        let toml_str = toml::to_string(&settings).unwrap();
        let deserialized: AppSettings = toml::from_str(&toml_str).unwrap();
        assert_eq!(settings, deserialized);
    }

    #[test]
    fn test_default_logging_settings() {
        let logging = AppSettings::default().logging;
        assert_eq!(logging.backend_level, BackendLogLevel::Warning);
        assert!(!logging.connection_log);
        assert_eq!(logging, LoggingSettings::default());
    }

    #[test]
    fn test_legacy_settings_toml_missing_logging_defaults() {
        let toml_str = "version = 1\nsocks_port = 1080\nhttp_port = 1081\nauto_update_subscriptions = true\nsubscription_update_interval_secs = 86400\nauto_update_geodata = true\ngeodata_update_interval_secs = 604800\nlanguage = \"english\"\nminimize_to_tray = true\nnotifications_enabled = true\nonboarding_complete = false\n[backend]\nbackend_type = \"xray\"\n[dns]\nenabled = false\n";
        let settings: AppSettings = toml::from_str(toml_str).unwrap();
        assert_eq!(settings.logging.backend_level, BackendLogLevel::Warning);
        assert!(!settings.logging.connection_log);
    }

    #[test]
    fn test_logging_section_missing_key_defaults() {
        let toml_str = format!(
            "{}[logging]\nconnection_log = true\n",
            "version = 1\nsocks_port = 1080\nhttp_port = 1081\nauto_update_subscriptions = true\nsubscription_update_interval_secs = 86400\nauto_update_geodata = true\ngeodata_update_interval_secs = 604800\nlanguage = \"english\"\nminimize_to_tray = true\nnotifications_enabled = true\nonboarding_complete = false\n[backend]\nbackend_type = \"xray\"\n[dns]\nenabled = false\n"
        );
        let settings: AppSettings = toml::from_str(&toml_str).unwrap();
        assert_eq!(settings.logging.backend_level, BackendLogLevel::Warning);
        assert!(settings.logging.connection_log);
    }

    #[test]
    fn test_logging_settings_toml_roundtrip_debug_connection_log() {
        let settings = AppSettings {
            logging: LoggingSettings {
                backend_level: BackendLogLevel::Debug,
                connection_log: true,
            },
            ..AppSettings::default()
        };
        let toml_str = toml::to_string(&settings).unwrap();
        assert!(toml_str.contains("backend_level = \"debug\""));
        let deserialized: AppSettings = toml::from_str(&toml_str).unwrap();
        assert_eq!(deserialized.logging, settings.logging);
        assert_eq!(settings, deserialized);
    }

    #[test]
    fn test_validate_real_delay_url() {
        let valid = [
            "https://www.gstatic.com/generate_204",
            "http://cp.cloudflare.com/generate_204",
            "https://www.apple.com/library/test/success.html",
        ];
        for url in valid {
            assert!(
                AppSettings::validate_real_delay_url(url).is_ok(),
                "expected {url} to be valid"
            );
        }

        let invalid = ["not-a-url", "ftp://example.com/", "", "example.com"];
        for url in invalid {
            let result = AppSettings::validate_real_delay_url(url);
            assert!(result.is_err(), "expected {url} to be invalid");
            assert!(matches!(result, Err(ValidationError::InvalidTestUrl(_))));
        }
    }

    #[test]
    fn test_legacy_settings_toml_missing_tun_defaults_to_disabled() {
        let toml_str = "version = 1\nsocks_port = 1080\nhttp_port = 1081\nauto_update_subscriptions = true\nsubscription_update_interval_secs = 86400\nauto_update_geodata = true\ngeodata_update_interval_secs = 604800\nlanguage = \"english\"\nminimize_to_tray = true\nnotifications_enabled = true\nonboarding_complete = false\n[backend]\nbackend_type = \"xray\"\n[dns]\nenabled = false\n";
        let settings: AppSettings = toml::from_str(toml_str).unwrap();
        assert!(!settings.tun.enabled);
        assert_eq!(settings.tun.interface_name, "tun0");
        assert_eq!(settings.tun.mtu, 1500);
        assert_eq!(settings.tun.address_v4, "172.19.0.1/30");
        assert_eq!(settings.tun.stack, crate::models::TunStack::System);
    }

    #[test]
    fn test_tun_settings_round_trip() {
        let settings = AppSettings {
            tun: crate::models::TunConfig {
                enabled: true,
                interface_name: "vpn-tun".to_string(),
                mtu: 1400,
                address_v4: "198.18.0.1/30".to_string(),
                address_v6: None,
                stack: crate::models::TunStack::Gvisor,
                strict_route: false,
                dns_hijack: crate::models::DnsHijackMode::Native,
                exclude_routes: vec!["10.0.0.0/8".to_string()],
                exclude_processes: vec![],
                exclude_domains: vec![],
            },
            ..AppSettings::default()
        };
        let toml_str = toml::to_string(&settings).unwrap();
        let deserialized: AppSettings = toml::from_str(&toml_str).unwrap();
        assert_eq!(deserialized.tun, settings.tun);
        assert_eq!(settings, deserialized);
    }

    #[test]
    fn test_legacy_settings_toml_missing_antidpi_defaults_to_disabled() {
        let toml_str = "version = 1\nsocks_port = 1080\nhttp_port = 1081\nauto_update_subscriptions = true\nsubscription_update_interval_secs = 86400\nauto_update_geodata = true\ngeodata_update_interval_secs = 604800\nlanguage = \"english\"\nminimize_to_tray = true\nnotifications_enabled = true\nonboarding_complete = false\n[backend]\nbackend_type = \"xray\"\n[dns]\nenabled = false\n";
        let settings: AppSettings = toml::from_str(toml_str).unwrap();
        assert!(!settings.antidpi.enabled);
        assert_eq!(settings.antidpi.queue, crate::models::DEFAULT_ANTIDPI_QUEUE);
        assert!(settings.antidpi.strategies.is_empty());
        assert!(settings.antidpi.hostlist_path.is_none());
    }

    #[test]
    fn test_antidpi_settings_round_trip() {
        let settings = AppSettings {
            antidpi: crate::models::AntiDpiConfig {
                enabled: true,
                queue: 5,
                strategies: vec!["multisplit:pos=midsld".to_string()],
                hostlist_path: Some("/etc/v2ray-rs/hosts.txt".to_string()),
                domains: vec!["example.com".into()],
            },
            ..AppSettings::default()
        };
        let toml_str = toml::to_string(&settings).unwrap();
        let deserialized: AppSettings = toml::from_str(&toml_str).unwrap();
        assert_eq!(deserialized.antidpi, settings.antidpi);
        assert_eq!(settings, deserialized);
    }

    #[test]
    fn test_geo_aware_strategy_migrates_to_last_successful() {
        let settings: AppSettings =
            toml::from_str("version = 1\nsocks_port = 1080\nhttp_port = 1081\nauto_update_subscriptions = true\nsubscription_update_interval_secs = 86400\nauto_update_geodata = true\ngeodata_update_interval_secs = 604800\nlanguage = \"english\"\nminimize_to_tray = true\nnotifications_enabled = true\nonboarding_complete = false\nauto_resolve_strategy = \"geo-aware\"\n[backend]\nbackend_type = \"xray\"\n[dns]\nenabled = false\n").unwrap();

        assert_eq!(
            settings.auto_resolve_strategy,
            AutoResolveStrategy::LastSuccessful
        );
    }
}
