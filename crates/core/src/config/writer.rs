use std::path::PathBuf;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use crate::config::{ConfigError, ResolvedNodeSet, generator_for};
use crate::fs::atomic_write;
use crate::models::{AppSettings, BackendType, RoutingRule};
use crate::persistence::AppPaths;

pub struct ConfigWriter {
    output_dir: PathBuf,
    /// Whether `output_dir` came from `backend.config_output_dir`. A user-chosen
    /// directory keeps its existing permissions instead of being tightened.
    user_output_dir: bool,
    singbox_cache_path: Option<PathBuf>,
    rule_sets_dir: PathBuf,
}

impl ConfigWriter {
    pub fn new(settings: &AppSettings, paths: &AppPaths) -> Self {
        let user_output_dir = settings.backend.config_output_dir.is_some();
        let output_dir = settings
            .backend
            .config_output_dir
            .clone()
            .unwrap_or_else(|| paths.generated_dir());

        Self {
            output_dir,
            user_output_dir,
            singbox_cache_path: Some(paths.cache_dir().join("sing-box-cache.db")),
            rule_sets_dir: paths.geodata_dir().join("rule-sets"),
        }
    }

    #[cfg(test)]
    pub fn with_dir(dir: PathBuf) -> Self {
        Self {
            singbox_cache_path: Some(dir.join("sing-box-cache.db")),
            rule_sets_dir: dir.join("rule-sets"),
            output_dir: dir,
            user_output_dir: false,
        }
    }

    pub fn output_path(&self, backend: BackendType) -> PathBuf {
        let filename = match backend {
            BackendType::V2ray => "v2ray.json",
            BackendType::Xray => "xray.json",
            BackendType::SingBox => "sing-box.json",
        };
        self.output_dir.join(filename)
    }

    pub fn write_config(
        &self,
        nodes: &ResolvedNodeSet<'_>,
        rules: &[RoutingRule],
        settings: &AppSettings,
        connected_subnets: &[ipnet::IpNet],
    ) -> Result<PathBuf, ConfigError> {
        validate_runtime_inputs(nodes, rules, settings)?;

        let backend = settings.backend.backend_type;
        let generator = generator_for(backend);

        let effective_settings: AppSettings;
        let settings_for_generate =
            match AppSettings::validate_listen_address(&settings.listen_address) {
                Ok(()) => settings,
                Err(err) => {
                    log::warn!(
                        "invalid listen_address {:?}: {}; falling back to 127.0.0.1",
                        settings.listen_address,
                        err
                    );
                    effective_settings = AppSettings {
                        listen_address: "127.0.0.1".to_string(),
                        ..settings.clone()
                    };
                    &effective_settings
                }
            };

        let mut config = generator.generate(nodes, rules, settings_for_generate)?;
        if backend == BackendType::SingBox {
            crate::config::singbox::apply_local_rule_sets(&mut config, &self.rule_sets_dir);
            apply_singbox_cache_file(&mut config, settings, self.singbox_cache_path.as_deref());
            if settings.tun.enabled {
                crate::config::singbox::apply_connected_subnets(
                    &mut config,
                    &settings.tun,
                    connected_subnets,
                )?;
            }
        }
        let json = serde_json::to_string(&config)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(&self.output_dir)?;
            if !self.user_output_dir {
                let meta = std::fs::symlink_metadata(&self.output_dir)?;
                if !meta.file_type().is_dir() {
                    return Err(ConfigError::Io(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "config output directory must not be a symlink",
                    )));
                }
                std::fs::set_permissions(&self.output_dir, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(&self.output_dir)?;

        let path = self.output_path(backend);
        atomic_write(&path, json.as_bytes()).map_err(ConfigError::Io)?;

        Ok(path)
    }
}

/// Remote rule-sets are fetched synchronously at sing-box startup and a failed
/// fetch is fatal; the cache file lets every start after the first successful
/// fetch pass rule-set init offline. Path must be absolute — sing-box resolves
/// a bare name against its own working directory.
fn apply_singbox_cache_file(
    config: &mut serde_json::Value,
    settings: &AppSettings,
    cache_path: Option<&std::path::Path>,
) {
    let Some(cache_path) = cache_path else { return };
    let has_remote_ruleset = config["route"]["rule_set"]
        .as_array()
        .is_some_and(|sets| sets.iter().any(|s| s["type"] == "remote"));
    if !has_remote_ruleset && !settings.dns.fakeip.enabled {
        return;
    }
    let mut cache_file = serde_json::json!({
        "enabled": true,
        "path": cache_path,
    });
    if settings.dns.fakeip.enabled {
        cache_file["store_fakeip"] = serde_json::json!(true);
    }
    config["experimental"]["cache_file"] = cache_file;
}

pub fn validate_runtime_inputs(
    nodes: &ResolvedNodeSet<'_>,
    rules: &[RoutingRule],
    settings: &AppSettings,
) -> Result<(), ConfigError> {
    for node in std::iter::once(nodes.primary).chain(nodes.detour_nodes) {
        node.validate()?;
    }

    for rule in rules.iter().filter(|r| r.enabled) {
        crate::models::validate_rule_match(&rule.match_condition)
            .map_err(ConfigError::InvalidRule)?;
    }

    settings
        .validate_proxy_ports()
        .map_err(ConfigError::InvalidSettings)?;
    settings
        .validate_tcp_keepalive()
        .map_err(ConfigError::InvalidSettings)?;

    settings.dns.validate_for_runtime(settings.tun.enabled)?;

    if settings.tun.enabled {
        settings.tun.validate()?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    fn resolved(nodes: &[ProxyNode]) -> ResolvedNodeSet<'_> {
        ResolvedNodeSet::from_nodes(nodes).expect("non-empty node set")
    }
    use super::*;
    use crate::models::*;
    use crate::profile::AppProfile;

    fn sample_nodes() -> Vec<ProxyNode> {
        vec![ProxyNode::Shadowsocks(ShadowsocksConfig {
            address: "ss.example.com".into(),
            port: 8388,
            method: "aes-256-gcm".into(),
            password: "secret".into(),
            remark: Some("Test SS".into()),
        })]
    }

    fn sample_rules() -> Vec<RoutingRule> {
        vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::GeoIp {
                country_code: "RU".into(),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: None,
            via_node: None,
        }]
    }

    #[test]
    fn test_output_path_v2ray() {
        let writer = ConfigWriter::with_dir(PathBuf::from("/tmp/test"));
        assert_eq!(
            writer.output_path(BackendType::V2ray),
            PathBuf::from("/tmp/test/v2ray.json")
        );
    }

    #[test]
    fn test_output_path_xray() {
        let writer = ConfigWriter::with_dir(PathBuf::from("/tmp/test"));
        assert_eq!(
            writer.output_path(BackendType::Xray),
            PathBuf::from("/tmp/test/xray.json")
        );
    }

    #[test]
    fn test_output_path_singbox() {
        let writer = ConfigWriter::with_dir(PathBuf::from("/tmp/test"));
        assert_eq!(
            writer.output_path(BackendType::SingBox),
            PathBuf::from("/tmp/test/sing-box.json")
        );
    }

    #[test]
    fn test_write_config_creates_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let settings = AppSettings::default();

        let path = writer
            .write_config(&resolved(&sample_nodes()), &sample_rules(), &settings, &[])
            .unwrap();

        assert!(path.exists());
        let contents = std::fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&contents).unwrap();
        assert!(parsed["outbounds"].is_array());
    }

    #[test]
    fn test_write_config_v2ray() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::V2ray;

        let path = writer
            .write_config(&resolved(&sample_nodes()), &[], &settings, &[])
            .unwrap();

        assert!(path.to_str().unwrap().contains("v2ray.json"));
        let contents = std::fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&contents).unwrap();
        assert_eq!(parsed["outbounds"][0]["protocol"], "shadowsocks");
    }

    #[test]
    fn test_write_config_singbox() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::SingBox;

        let path = writer
            .write_config(&resolved(&sample_nodes()), &[], &settings, &[])
            .unwrap();

        assert!(path.to_str().unwrap().contains("sing-box.json"));
        let contents = std::fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&contents).unwrap();
        assert_eq!(parsed["outbounds"][0]["type"], "shadowsocks");
    }

    #[test]
    fn test_write_config_singbox_dns_geosite_enables_cache_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::SingBox;
        settings.dns.enabled = true;
        settings.dns.use_custom_rules = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "remote".into(),
            protocol: DnsProtocol::Doh,
            address: "1.1.1.1".into(),
            port: None,
            detour: None,
        }];
        settings.dns.rules = vec![DnsRule {
            match_condition: DnsRuleMatch::GeoSite {
                category: "google".into(),
            },
            server_tag: "remote".into(),
        }];

        let path = writer
            .write_config(&resolved(&sample_nodes()), &[], &settings, &[])
            .unwrap();

        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            parsed["dns"]["rules"][0]["rule_set"],
            serde_json::json!(["geosite-google"])
        );
        assert!(
            parsed["route"]["rule_set"]
                .as_array()
                .is_some_and(|sets| sets.iter().any(|s| s["tag"] == "geosite-google")),
            "DNS GeoSite rule-set is missing from route.rule_set"
        );
        assert_eq!(parsed["experimental"]["cache_file"]["enabled"], true);
    }

    #[test]
    fn test_write_config_singbox_cache_file_with_rulesets() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::SingBox;

        let path = writer
            .write_config(&resolved(&sample_nodes()), &sample_rules(), &settings, &[])
            .unwrap();

        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let cache_file = &parsed["experimental"]["cache_file"];
        assert_eq!(cache_file["enabled"], true);
        let cache_path = cache_file["path"].as_str().unwrap();
        assert!(std::path::Path::new(cache_path).is_absolute());
        assert!(cache_path.ends_with("sing-box-cache.db"));
        assert!(cache_file.get("store_fakeip").is_none());
    }

    #[test]
    fn test_write_config_singbox_cache_file_stores_fakeip_when_enabled() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::SingBox;
        settings.dns.enabled = true;
        settings.dns.fakeip.enabled = true;

        let path = writer
            .write_config(&resolved(&sample_nodes()), &sample_rules(), &settings, &[])
            .unwrap();

        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["experimental"]["cache_file"]["store_fakeip"], true);
    }

    #[test]
    fn test_write_config_singbox_uses_local_rulesets_when_cached() {
        let dir = tempfile::TempDir::new().unwrap();
        let rule_sets_dir = dir.path().join("rule-sets");
        std::fs::create_dir_all(&rule_sets_dir).unwrap();
        std::fs::write(rule_sets_dir.join("geoip-ru.srs"), b"fake").unwrap();
        std::fs::write(rule_sets_dir.join("geosite-google.srs"), b"fake").unwrap();

        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::SingBox;

        let rules = vec![
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::GeoIp {
                    country_code: "RU".into(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            },
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::GeoSite {
                    category: "google".into(),
                },
                action: RuleAction::Proxy,
                enabled: true,
                group: None,
                via_node: None,
            },
        ];

        let path = writer
            .write_config(&resolved(&sample_nodes()), &rules, &settings, &[])
            .unwrap();

        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let rule_sets = parsed["route"]["rule_set"].as_array().unwrap();
        let geoip = rule_sets.iter().find(|r| r["tag"] == "geoip-ru").unwrap();
        assert_eq!(geoip["type"], "local");
        assert!(std::path::Path::new(geoip["path"].as_str().unwrap()).is_absolute());
        let geosite = rule_sets
            .iter()
            .find(|r| r["tag"] == "geosite-google")
            .unwrap();
        assert_eq!(geosite["type"], "local");

        assert!(
            parsed.get("experimental").is_none(),
            "no remote rule-sets left, cache_file should not be enabled"
        );
    }

    #[test]
    fn test_write_config_singbox_mixed_local_and_remote_keeps_cache_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let rule_sets_dir = dir.path().join("rule-sets");
        std::fs::create_dir_all(&rule_sets_dir).unwrap();
        std::fs::write(rule_sets_dir.join("geoip-ru.srs"), b"fake").unwrap();

        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::SingBox;

        let rules = vec![
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::GeoIp {
                    country_code: "RU".into(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            },
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::GeoSite {
                    category: "google".into(),
                },
                action: RuleAction::Proxy,
                enabled: true,
                group: None,
                via_node: None,
            },
        ];

        let path = writer
            .write_config(&resolved(&sample_nodes()), &rules, &settings, &[])
            .unwrap();

        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let rule_sets = parsed["route"]["rule_set"].as_array().unwrap();
        let geoip = rule_sets.iter().find(|r| r["tag"] == "geoip-ru").unwrap();
        assert_eq!(geoip["type"], "local");
        let geosite = rule_sets
            .iter()
            .find(|r| r["tag"] == "geosite-google")
            .unwrap();
        assert_eq!(geosite["type"], "remote");

        assert_eq!(parsed["experimental"]["cache_file"]["enabled"], true);
    }

    #[test]
    fn test_write_config_singbox_no_cache_file_without_rulesets() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::SingBox;

        let path = writer
            .write_config(&resolved(&sample_nodes()), &[], &settings, &[])
            .unwrap();

        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(parsed.get("experimental").is_none());
    }

    #[test]
    fn test_write_config_overwrites_atomically() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let settings = AppSettings::default();

        let path = writer
            .write_config(&resolved(&sample_nodes()), &[], &settings, &[])
            .unwrap();
        let first_contents = std::fs::read_to_string(&path).unwrap();

        let path2 = writer
            .write_config(&resolved(&sample_nodes()), &sample_rules(), &settings, &[])
            .unwrap();
        let second_contents = std::fs::read_to_string(&path2).unwrap();

        assert_ne!(first_contents, second_contents);
        assert!(second_contents.contains("geoip"));
    }

    #[test]
    fn validate_runtime_inputs_rejects_invalid_node_and_settings() {
        let invalid_node = vec![ProxyNode::Shadowsocks(ShadowsocksConfig {
            address: "ss.example.com".into(),
            port: 8388,
            method: String::new(),
            password: "secret".into(),
            remark: None,
        })];
        assert!(matches!(
            validate_runtime_inputs(&resolved(&invalid_node), &[], &AppSettings::default()),
            Err(ConfigError::InvalidProxyNode(_))
        ));

        let settings = AppSettings {
            socks_port: 0,
            ..AppSettings::default()
        };
        assert!(matches!(
            validate_runtime_inputs(&resolved(&sample_nodes()), &[], &settings),
            Err(ConfigError::InvalidSettings(
                ValidationError::InvalidProxyPort(0)
            ))
        ));
    }

    #[test]
    fn test_write_config_error_on_empty_nodes() {
        assert!(matches!(
            ResolvedNodeSet::from_nodes(&[]),
            Err(ConfigError::NoNodes)
        ));
    }

    #[test]
    fn test_write_config_still_rejects_257_explicit_exclude_routes() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::SingBox;
        settings.tun.enabled = true;
        settings.tun.exclude_routes = (0..257).map(|i| format!("10.{i}.0.0/16")).collect();

        let result = writer.write_config(&resolved(&sample_nodes()), &[], &settings, &[]);
        assert!(matches!(
            result,
            Err(ConfigError::InvalidTun(
                ValidationError::TooManyExcludedRoutes(257)
            ))
        ));
    }

    #[test]
    fn unsupported_keepalive_is_rejected_before_writing_backend_config() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        for secs in [32_768, u32::MAX] {
            let settings = AppSettings {
                tcp_keepalive_secs: secs,
                ..AppSettings::default()
            };
            let result = writer.write_config(&resolved(&sample_nodes()), &[], &settings, &[]);
            assert!(matches!(
                result,
                Err(ConfigError::InvalidSettings(ValidationError::InvalidTcpKeepalive(value))) if value == secs
            ));
        }
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn test_write_config_rejects_invalid_proxy_node() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let settings = AppSettings::default();
        let nodes = vec![ProxyNode::Shadowsocks(ShadowsocksConfig {
            address: "example.com".into(),
            port: 8388,
            method: String::new(),
            password: "secret".into(),
            remark: None,
        })];

        let result = writer.write_config(&resolved(&nodes), &[], &settings, &[]);
        assert!(matches!(result, Err(ConfigError::InvalidProxyNode(_))));
    }

    #[test]
    fn test_write_config_rejects_invalid_routing_rule() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let settings = AppSettings::default();
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::Domain {
                pattern: "bad_domain.com".into(),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let result = writer.write_config(&resolved(&sample_nodes()), &rules, &settings, &[]);
        assert!(matches!(result, Err(ConfigError::InvalidRule(_))));
    }

    #[test]
    fn test_write_config_accepts_dns_protocols_that_fall_back_in_generators() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "test".into(),
            protocol: DnsProtocol::Dot,
            address: "1.1.1.1".into(),
            port: None,
            detour: None,
        }];

        let result = writer.write_config(&resolved(&sample_nodes()), &[], &settings, &[]);
        assert!(result.is_ok());
    }

    #[test]
    fn test_write_creates_output_dir() {
        let dir = tempfile::TempDir::new().unwrap();
        let nested = dir.path().join("nested").join("output");
        let writer = ConfigWriter::with_dir(nested.clone());
        let settings = AppSettings::default();

        let path = writer
            .write_config(&resolved(&sample_nodes()), &[], &settings, &[])
            .unwrap();

        assert!(nested.exists());
        assert!(path.exists());
    }

    #[test]
    fn test_write_config_preserves_user_output_dir_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::TempDir::new().unwrap();
        let output = dir.path().join("external");
        std::fs::create_dir_all(&output).unwrap();
        std::fs::set_permissions(&output, std::fs::Permissions::from_mode(0o755)).unwrap();

        let paths = AppPaths::for_profile_in(AppProfile::Test, dir.path());
        let mut settings = AppSettings::default();
        settings.backend.config_output_dir = Some(output.clone());

        ConfigWriter::new(&settings, &paths)
            .write_config(&resolved(&sample_nodes()), &[], &settings, &[])
            .unwrap();

        let mode = std::fs::metadata(&output).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "user-chosen directory must keep its mode");
    }

    #[test]
    fn test_write_config_rejects_colliding_proxy_ports() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().join("out"));
        let settings = AppSettings {
            socks_port: 1080,
            http_port: 1080,
            ..AppSettings::default()
        };

        let err = writer
            .write_config(&resolved(&sample_nodes()), &[], &settings, &[])
            .unwrap_err();
        assert!(matches!(err, ConfigError::InvalidSettings(_)));
    }

    #[test]
    fn test_config_writer_new_uses_user_override() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, dir.path());
        let mut settings = AppSettings::default();
        settings.backend.config_output_dir = Some(PathBuf::from("/custom/path"));

        let writer = ConfigWriter::new(&settings, &paths);
        assert_eq!(
            writer.output_path(BackendType::Xray),
            PathBuf::from("/custom/path/xray.json")
        );
    }

    #[test]
    fn test_config_writer_new_uses_default_path() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, dir.path());
        let settings = AppSettings::default();

        let writer = ConfigWriter::new(&settings, &paths);
        let expected = dir
            .path()
            .join("runtime")
            .join("generated")
            .join("xray.json");
        assert_eq!(writer.output_path(BackendType::Xray), expected);
    }

    #[test]
    fn test_write_config_falls_back_when_listen_address_invalid() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let settings = AppSettings {
            listen_address: "not-an-ip".to_string(),
            ..AppSettings::default()
        };

        let path = writer
            .write_config(&resolved(&sample_nodes()), &[], &settings, &[])
            .expect("invalid listen_address should fall back, not fail");

        let contents = std::fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&contents).unwrap();
        let inbounds = parsed["inbounds"].as_array().unwrap();
        for inbound in inbounds {
            assert_eq!(inbound["listen"], "127.0.0.1");
        }
    }

    #[test]
    fn test_write_config_preserves_valid_listen_address() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let settings = AppSettings {
            listen_address: "0.0.0.0".to_string(),
            ..AppSettings::default()
        };

        let path = writer
            .write_config(&resolved(&sample_nodes()), &[], &settings, &[])
            .unwrap();

        let contents = std::fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&contents).unwrap();
        let inbounds = parsed["inbounds"].as_array().unwrap();
        for inbound in inbounds {
            assert_eq!(inbound["listen"], "0.0.0.0");
        }
    }

    #[test]
    fn test_full_pipeline_all_backends() {
        let dir = tempfile::TempDir::new().unwrap();
        let nodes = sample_nodes();
        let rules = sample_rules();

        for backend in [BackendType::V2ray, BackendType::Xray, BackendType::SingBox] {
            let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
            let mut settings = AppSettings::default();
            settings.backend.backend_type = backend;

            let path = writer
                .write_config(&resolved(&nodes), &rules, &settings, &[])
                .unwrap();
            assert!(path.exists());

            let contents = std::fs::read_to_string(&path).unwrap();
            let parsed: serde_json::Value = serde_json::from_str(&contents).unwrap();

            match backend {
                BackendType::V2ray | BackendType::Xray => {
                    assert!(parsed["routing"]["rules"].is_array());
                }
                BackendType::SingBox => {
                    assert!(parsed["route"]["rules"].is_array());
                }
            }
        }
    }

    #[test]
    fn singbox_fakeip_emits_cache_file_without_remote_rulesets() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::SingBox;
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "remote".into(),
            protocol: DnsProtocol::Doh,
            address: "1.1.1.1".into(),
            port: None,
            detour: None,
        }];
        settings.dns.fakeip.enabled = true;

        let path = writer
            .write_config(&resolved(&sample_nodes()), &[], &settings, &[])
            .unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["experimental"]["cache_file"]["enabled"], true);
        assert_eq!(parsed["experimental"]["cache_file"]["store_fakeip"], true);
    }

    #[test]
    fn validate_runtime_inputs_ignores_disabled_invalid_rules() {
        let settings = AppSettings::default();
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::DomainKeyword {
                keyword: "*.legacy".into(),
            },
            action: RuleAction::Direct,
            enabled: false,
            group: None,
            via_node: None,
        }];
        assert!(validate_runtime_inputs(&resolved(&sample_nodes()), &rules, &settings).is_ok());
    }
}
