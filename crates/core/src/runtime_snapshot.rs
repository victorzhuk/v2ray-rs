use std::path::PathBuf;

use crate::models::{
    AntiDpiConfig, AppSettings, AutoResolveStrategy, BackendType, DnsConfig, LoggingSettings,
    ManualNode, RoutingRuleSet, Subscription, TunConfig,
};

#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeConfigSnapshot {
    pub backend_type: BackendType,
    pub binary_path: Option<PathBuf>,
    pub config_output_dir: Option<PathBuf>,
    pub socks_port: u16,
    pub http_port: u16,
    pub listen_address: String,
    pub dns: DnsConfig,
    pub routing: RoutingRuleSet,
    pub manual_nodes: Vec<ManualNode>,
    pub subscriptions: Vec<Subscription>,
    pub auto_resolve_strategy: AutoResolveStrategy,
    pub use_real_delay_for_lowest_latency: bool,
    pub tun: TunConfig,
    pub antidpi: AntiDpiConfig,
    pub idle_timeout_secs: u32,
    pub ws_heartbeat_secs: u32,
    pub tcp_keepalive_secs: u32,
    pub logging: LoggingSettings,
    pub timestamp: i64,
}

impl RuntimeConfigSnapshot {
    pub fn diverges_from(
        &self,
        settings: &AppSettings,
        routing: &RoutingRuleSet,
        manual_nodes: &[ManualNode],
        subscriptions: &[Subscription],
    ) -> bool {
        self.backend_type != settings.backend.backend_type
            || self.binary_path != settings.backend.binary_path
            || self.config_output_dir != settings.backend.config_output_dir
            || self.socks_port != settings.socks_port
            || self.http_port != settings.http_port
            || self.listen_address != settings.listen_address
            || self.dns != settings.dns
            || self.routing != *routing
            || self.manual_nodes != manual_nodes
            || !subscriptions_runtime_state_eq(&self.subscriptions, subscriptions)
            || self.auto_resolve_strategy != settings.auto_resolve_strategy
            || self.use_real_delay_for_lowest_latency != settings.real_delay.use_for_lowest_latency
            || self.tun != settings.tun
            || self.antidpi != settings.antidpi
            || self.idle_timeout_secs != settings.idle_timeout_secs
            || self.ws_heartbeat_secs != settings.ws_heartbeat_secs
            || self.tcp_keepalive_secs != settings.tcp_keepalive_secs
            || self.logging != settings.logging
    }

    pub fn restore_settings(&self, settings: &mut AppSettings) {
        settings.backend.backend_type = self.backend_type;
        settings.backend.binary_path = self.binary_path.clone();
        settings.backend.config_output_dir = self.config_output_dir.clone();
        settings.socks_port = self.socks_port;
        settings.http_port = self.http_port;
        settings.listen_address = self.listen_address.clone();
        settings.dns = self.dns.clone();
        settings.auto_resolve_strategy = self.auto_resolve_strategy;
        settings.real_delay.use_for_lowest_latency = self.use_real_delay_for_lowest_latency;
        settings.tun = self.tun.clone();
        settings.antidpi = self.antidpi.clone();
        settings.idle_timeout_secs = self.idle_timeout_secs;
        settings.ws_heartbeat_secs = self.ws_heartbeat_secs;
        settings.tcp_keepalive_secs = self.tcp_keepalive_secs;
        settings.logging = self.logging;
    }

    pub fn restore_manual_nodes(&self) -> Vec<ManualNode> {
        self.manual_nodes.clone()
    }

    pub fn restore_subscriptions(&self) -> Vec<Subscription> {
        self.subscriptions.clone()
    }
}

pub fn subscriptions_runtime_state_eq(lhs: &[Subscription], rhs: &[Subscription]) -> bool {
    lhs.len() == rhs.len()
        && lhs
            .iter()
            .zip(rhs)
            .all(|(left, right)| left.runtime_state_eq(right))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{BackendLogLevel, Language};

    fn make_snapshot(backend_type: BackendType, binary_path: &str) -> RuntimeConfigSnapshot {
        RuntimeConfigSnapshot {
            backend_type,
            binary_path: Some(PathBuf::from(binary_path)),
            config_output_dir: None,
            socks_port: 1080,
            http_port: 1081,
            listen_address: "127.0.0.1".to_string(),
            dns: DnsConfig::default(),
            routing: RoutingRuleSet::new(),
            manual_nodes: Vec::new(),
            subscriptions: Vec::new(),
            auto_resolve_strategy: AutoResolveStrategy::default(),
            use_real_delay_for_lowest_latency: false,
            tun: TunConfig::default(),
            antidpi: AntiDpiConfig::default(),
            idle_timeout_secs: AppSettings::default().idle_timeout_secs,
            ws_heartbeat_secs: 0,
            tcp_keepalive_secs: AppSettings::default().tcp_keepalive_secs,
            logging: LoggingSettings::default(),
            timestamp: 1234567890,
        }
    }

    #[test]
    fn test_runtime_config_snapshot_creation() {
        let snapshot = make_snapshot(BackendType::Xray, "/usr/bin/xray");

        assert_eq!(snapshot.backend_type, BackendType::Xray);
        assert_eq!(snapshot.binary_path, Some(PathBuf::from("/usr/bin/xray")));
        assert_eq!(snapshot.socks_port, 1080);
        assert_eq!(snapshot.http_port, 1081);
        assert_eq!(snapshot.listen_address, "127.0.0.1");
        assert_eq!(snapshot.timestamp, 1234567890);
    }

    #[test]
    fn test_runtime_config_snapshot_equality() {
        let snapshot1 = make_snapshot(BackendType::Xray, "/usr/bin/xray");
        let snapshot2 = make_snapshot(BackendType::Xray, "/usr/bin/xray");

        assert_eq!(snapshot1, snapshot2);
    }

    #[test]
    fn test_runtime_config_snapshot_inequality() {
        let snapshot1 = make_snapshot(BackendType::Xray, "/usr/bin/xray");
        let snapshot2 = make_snapshot(BackendType::V2ray, "/usr/bin/v2ray");

        assert_ne!(snapshot1, snapshot2);
    }

    #[test]
    fn test_runtime_config_snapshot_detects_runtime_divergence() {
        let snapshot = make_snapshot(BackendType::Xray, "/usr/bin/xray");

        let mut settings = AppSettings {
            backend: crate::models::BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(PathBuf::from("/usr/bin/xray")),
                ..crate::models::BackendConfig::default()
            },
            ..AppSettings::default()
        };

        assert!(!snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.http_port = 2081;
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.listen_address = "0.0.0.0".to_string();
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));
    }

    #[test]
    fn test_runtime_config_snapshot_detects_config_output_dir_divergence() {
        let snapshot = make_snapshot(BackendType::Xray, "/usr/bin/xray");
        let mut settings = AppSettings {
            backend: crate::models::BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(PathBuf::from("/usr/bin/xray")),
                config_output_dir: None,
            },
            socks_port: 1080,
            http_port: 1081,
            ..AppSettings::default()
        };

        assert!(!snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.backend.config_output_dir = Some(PathBuf::from("/srv/v2ray-rs"));
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));
    }

    #[test]
    fn test_runtime_config_snapshot_restore_only_updates_runtime_fields() {
        let snapshot = RuntimeConfigSnapshot {
            backend_type: BackendType::SingBox,
            binary_path: Some(PathBuf::from("/usr/bin/sing-box")),
            config_output_dir: None,
            socks_port: 2080,
            http_port: 2081,
            listen_address: "0.0.0.0".to_string(),
            dns: DnsConfig::default(),
            routing: RoutingRuleSet::new(),
            manual_nodes: Vec::new(),
            subscriptions: Vec::new(),
            auto_resolve_strategy: AutoResolveStrategy::default(),
            use_real_delay_for_lowest_latency: false,
            tun: TunConfig::default(),
            antidpi: AntiDpiConfig::default(),
            idle_timeout_secs: AppSettings::default().idle_timeout_secs,
            ws_heartbeat_secs: 0,
            tcp_keepalive_secs: AppSettings::default().tcp_keepalive_secs,
            logging: LoggingSettings::default(),
            timestamp: 1234567890,
        };

        let mut settings = AppSettings {
            language: Language::Russian,
            minimize_to_tray: false,
            ..AppSettings::default()
        };

        snapshot.restore_settings(&mut settings);

        assert_eq!(settings.backend.backend_type, BackendType::SingBox);
        assert_eq!(
            settings.backend.binary_path,
            Some(PathBuf::from("/usr/bin/sing-box"))
        );
        assert_eq!(settings.socks_port, 2080);
        assert_eq!(settings.http_port, 2081);
        assert_eq!(settings.listen_address, "0.0.0.0");
        assert_eq!(settings.language, Language::Russian);
        assert!(!settings.minimize_to_tray);
    }

    #[test]
    fn test_runtime_config_snapshot_detects_strategy_divergence() {
        let snapshot = make_snapshot(BackendType::Xray, "/usr/bin/xray");
        let mut settings = AppSettings {
            backend: crate::models::BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(PathBuf::from("/usr/bin/xray")),
                ..crate::models::BackendConfig::default()
            },
            ..AppSettings::default()
        };

        assert!(!snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.auto_resolve_strategy = AutoResolveStrategy::LowestLatency;
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));
    }

    #[test]
    fn test_runtime_config_snapshot_detects_real_delay_lowest_latency_divergence() {
        let snapshot = make_snapshot(BackendType::Xray, "/usr/bin/xray");
        let mut settings = AppSettings {
            backend: crate::models::BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(PathBuf::from("/usr/bin/xray")),
                ..crate::models::BackendConfig::default()
            },
            ..AppSettings::default()
        };

        assert!(!snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.real_delay.use_for_lowest_latency = true;
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));
    }

    #[test]
    fn test_runtime_config_snapshot_restores_strategy_and_real_delay() {
        let snapshot = RuntimeConfigSnapshot {
            auto_resolve_strategy: AutoResolveStrategy::LastSuccessful,
            use_real_delay_for_lowest_latency: true,
            ..make_snapshot(BackendType::Xray, "/usr/bin/xray")
        };

        let mut settings = AppSettings::default();
        snapshot.restore_settings(&mut settings);

        assert_eq!(
            settings.auto_resolve_strategy,
            AutoResolveStrategy::LastSuccessful
        );
        assert!(settings.real_delay.use_for_lowest_latency);
    }

    #[test]
    fn test_runtime_config_snapshot_detects_manual_node_divergence() {
        use crate::models::{ProxyNode, TransportSettings, VlessConfig};

        let snapshot = RuntimeConfigSnapshot {
            backend_type: BackendType::Xray,
            binary_path: Some(PathBuf::from("/usr/bin/xray")),
            config_output_dir: None,
            socks_port: 1080,
            http_port: 1081,
            listen_address: "127.0.0.1".to_string(),
            dns: DnsConfig::default(),
            routing: RoutingRuleSet::new(),
            manual_nodes: vec![ManualNode::with_id(
                uuid::Uuid::nil(),
                ProxyNode::Vless(VlessConfig {
                    address: "example.com".into(),
                    port: 443,
                    uuid: "snapshot-node".into(),
                    encryption: None,
                    flow: None,
                    transport: TransportSettings::Tcp,
                    tls: None,
                    remark: Some("Snapshot".into()),
                }),
                true,
            )],
            subscriptions: Vec::new(),
            auto_resolve_strategy: AutoResolveStrategy::default(),
            use_real_delay_for_lowest_latency: false,
            tun: TunConfig::default(),
            antidpi: AntiDpiConfig::default(),
            idle_timeout_secs: AppSettings::default().idle_timeout_secs,
            ws_heartbeat_secs: 0,
            tcp_keepalive_secs: AppSettings::default().tcp_keepalive_secs,
            logging: LoggingSettings::default(),
            timestamp: 1234567890,
        };

        let settings = AppSettings {
            backend: crate::models::BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(PathBuf::from("/usr/bin/xray")),
                ..crate::models::BackendConfig::default()
            },
            ..AppSettings::default()
        };

        assert!(!snapshot.diverges_from(
            &settings,
            &RoutingRuleSet::new(),
            &snapshot.manual_nodes,
            &[]
        ));

        let changed_nodes = vec![ManualNode::with_id(
            uuid::Uuid::nil(),
            ProxyNode::Vless(VlessConfig {
                address: "changed.example.com".into(),
                port: 443,
                uuid: "snapshot-node".into(),
                encryption: None,
                flow: None,
                transport: TransportSettings::Tcp,
                tls: None,
                remark: Some("Snapshot".into()),
            }),
            true,
        )];

        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &changed_nodes, &[]));
    }

    #[test]
    fn test_runtime_config_snapshot_restores_manual_nodes() {
        use crate::models::{ProxyNode, TransportSettings, VlessConfig};

        let manual_nodes = vec![ManualNode::with_id(
            uuid::Uuid::nil(),
            ProxyNode::Vless(VlessConfig {
                address: "example.com".into(),
                port: 443,
                uuid: "snapshot-node".into(),
                encryption: None,
                flow: None,
                transport: TransportSettings::Tcp,
                tls: None,
                remark: Some("Snapshot".into()),
            }),
            true,
        )];

        let snapshot = RuntimeConfigSnapshot {
            backend_type: BackendType::Xray,
            binary_path: Some(PathBuf::from("/usr/bin/xray")),
            config_output_dir: None,
            socks_port: 1080,
            http_port: 1081,
            listen_address: "127.0.0.1".to_string(),
            dns: DnsConfig::default(),
            routing: RoutingRuleSet::new(),
            manual_nodes: manual_nodes.clone(),
            subscriptions: Vec::new(),
            auto_resolve_strategy: AutoResolveStrategy::default(),
            use_real_delay_for_lowest_latency: false,
            tun: TunConfig::default(),
            antidpi: AntiDpiConfig::default(),
            idle_timeout_secs: AppSettings::default().idle_timeout_secs,
            ws_heartbeat_secs: 0,
            tcp_keepalive_secs: AppSettings::default().tcp_keepalive_secs,
            logging: LoggingSettings::default(),
            timestamp: 1234567890,
        };

        assert_eq!(snapshot.restore_manual_nodes(), manual_nodes);
    }

    #[test]
    fn test_runtime_config_snapshot_detects_tun_divergence() {
        let snapshot = make_snapshot(BackendType::Xray, "/usr/bin/xray");
        let mut settings = AppSettings {
            backend: crate::models::BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(PathBuf::from("/usr/bin/xray")),
                ..crate::models::BackendConfig::default()
            },
            ..AppSettings::default()
        };

        assert!(!snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.tun.enabled = true;
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.tun = TunConfig::default();
        settings.tun.interface_name = "tun9".to_string();
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.tun = TunConfig::default();
        settings.tun.strict_route = false;
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));
    }

    #[test]
    fn test_runtime_config_snapshot_detects_antidpi_divergence() {
        let snapshot = make_snapshot(BackendType::Xray, "/usr/bin/xray");
        let mut settings = AppSettings {
            backend: crate::models::BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(PathBuf::from("/usr/bin/xray")),
                ..crate::models::BackendConfig::default()
            },
            ..AppSettings::default()
        };

        assert!(!snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.antidpi.enabled = true;
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.antidpi = AntiDpiConfig::default();
        settings.antidpi.queue = snapshot.antidpi.queue + 1;
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.antidpi = AntiDpiConfig::default();
        settings.antidpi.strategies = vec!["multisplit:pos=midsld".to_string()];
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.antidpi.strategies = vec!["multisplit:pos=2".to_string()];
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.antidpi = AntiDpiConfig::default();
        settings.antidpi.domains = vec!["example.com".into()];
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));
    }

    #[test]
    fn test_runtime_config_snapshot_restores_antidpi() {
        let antidpi = AntiDpiConfig {
            enabled: true,
            queue: 7,
            strategies: vec!["fake:blob=quic:repeats=11".to_string()],
            hostlist_path: Some("/etc/v2ray-rs/hosts.txt".to_string()),
            domains: vec!["example.com".into()],
        };
        let snapshot = RuntimeConfigSnapshot {
            antidpi: antidpi.clone(),
            ..make_snapshot(BackendType::Xray, "/usr/bin/xray")
        };

        let mut settings = AppSettings::default();
        snapshot.restore_settings(&mut settings);

        assert_eq!(settings.antidpi, antidpi);
    }

    #[test]
    fn test_runtime_config_snapshot_detects_idle_timeout_divergence() {
        let snapshot = make_snapshot(BackendType::Xray, "/usr/bin/xray");
        let mut settings = AppSettings {
            backend: crate::models::BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(PathBuf::from("/usr/bin/xray")),
                ..crate::models::BackendConfig::default()
            },
            ..AppSettings::default()
        };

        assert!(!snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.idle_timeout_secs = snapshot.idle_timeout_secs + 300;
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));
    }

    #[test]
    fn test_runtime_config_snapshot_detects_ws_heartbeat_divergence() {
        let snapshot = make_snapshot(BackendType::Xray, "/usr/bin/xray");
        let mut settings = AppSettings {
            backend: crate::models::BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(PathBuf::from("/usr/bin/xray")),
                ..crate::models::BackendConfig::default()
            },
            ..AppSettings::default()
        };

        assert!(!snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.ws_heartbeat_secs = 15;
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));
    }

    #[test]
    fn test_runtime_config_snapshot_detects_and_restores_tcp_keepalive_changes() {
        let snapshot = make_snapshot(BackendType::Xray, "/usr/bin/xray");
        let mut settings = AppSettings {
            backend: crate::models::BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(PathBuf::from("/usr/bin/xray")),
                ..crate::models::BackendConfig::default()
            },
            ..AppSettings::default()
        };
        let rules = RoutingRuleSet::new();
        assert!(!snapshot.diverges_from(&settings, &rules, &[], &[]));

        settings.tcp_keepalive_secs = 0;
        assert!(snapshot.diverges_from(&settings, &rules, &[], &[]));

        snapshot.restore_settings(&mut settings);
        assert_eq!(settings.tcp_keepalive_secs, snapshot.tcp_keepalive_secs);
        assert!(!snapshot.diverges_from(&settings, &rules, &[], &[]));
    }

    #[test]
    fn test_runtime_config_snapshot_detects_logging_divergence() {
        let snapshot = make_snapshot(BackendType::Xray, "/usr/bin/xray");
        let mut settings = AppSettings {
            backend: crate::models::BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(PathBuf::from("/usr/bin/xray")),
                ..crate::models::BackendConfig::default()
            },
            ..AppSettings::default()
        };

        assert!(!snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.logging.backend_level = BackendLogLevel::Debug;
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.logging = LoggingSettings::default();
        assert!(!snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));

        settings.logging.connection_log = true;
        assert!(snapshot.diverges_from(&settings, &RoutingRuleSet::new(), &[], &[]));
    }

    #[test]
    fn test_runtime_config_snapshot_restores_logging() {
        let logging = LoggingSettings {
            backend_level: BackendLogLevel::Debug,
            connection_log: true,
        };
        let snapshot = RuntimeConfigSnapshot {
            logging,
            ..make_snapshot(BackendType::Xray, "/usr/bin/xray")
        };

        let mut settings = AppSettings::default();
        snapshot.restore_settings(&mut settings);

        assert_eq!(settings.logging, logging);
    }

    #[test]
    fn test_runtime_config_snapshot_restores_tun_and_timeouts() {
        let tun = TunConfig {
            enabled: true,
            interface_name: "tun9".to_string(),
            ..TunConfig::default()
        };

        let snapshot = RuntimeConfigSnapshot {
            tun,
            idle_timeout_secs: 300,
            ws_heartbeat_secs: 15,
            ..make_snapshot(BackendType::Xray, "/usr/bin/xray")
        };

        let mut settings = AppSettings {
            idle_timeout_secs: 1200,
            ws_heartbeat_secs: 30,
            ..AppSettings::default()
        };

        snapshot.restore_settings(&mut settings);

        assert!(settings.tun.enabled);
        assert_eq!(settings.tun.interface_name, "tun9");
        assert_eq!(settings.idle_timeout_secs, 300);
        assert_eq!(settings.ws_heartbeat_secs, 15);
    }
}
