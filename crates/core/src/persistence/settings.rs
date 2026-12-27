use std::collections::HashMap;

use toml::Value as TomlValue;
use uuid::Uuid;

use crate::fs::atomic_write;
use crate::models::{AppSettings, Language};

use super::{AppPaths, PersistenceError, RefMigration, read_file};

pub fn save_settings(paths: &AppPaths, settings: &AppSettings) -> Result<(), PersistenceError> {
    validate_for_save(settings)?;
    paths.ensure_dirs()?;
    let toml_str = toml::to_string_pretty(settings)?;
    atomic_write(&paths.settings_path(), toml_str.as_bytes()).map_err(PersistenceError::Io)
}

/// Runs before any filesystem effect (directory creation, serialization write)
/// so a rejected save leaves the existing file byte-identical.
fn validate_for_save(settings: &AppSettings) -> Result<(), PersistenceError> {
    settings
        .validate_tcp_keepalive()
        .and_then(|()| settings.antidpi.validate())
        .and_then(|()| settings.validate_proxy_ports())
        .and_then(|()| {
            if settings.tun.enabled {
                settings.tun.validate()
            } else {
                Ok(())
            }
        })
        .map_err(|e| PersistenceError::InvalidSettings(e.to_string()))?;
    settings
        .dns
        .validate_server_detours()
        .map_err(|e| PersistenceError::InvalidSettings(e.to_string()))
}

pub fn load_settings(paths: &AppPaths) -> Result<AppSettings, PersistenceError> {
    let path = paths.settings_path();
    if !path.exists() {
        return Ok(AppSettings::default());
    }
    let contents = read_file(&path)?;
    let mut raw: TomlValue = match toml::from_str(&contents) {
        Ok(raw) => raw,
        Err(e) => return Err(PersistenceError::CorruptConfig(e.to_string())),
    };
    let (node_ids, map_loaded) = match load_subscription_node_map(paths) {
        Ok(map) => (map, true),
        Err(e) => {
            log::warn!("failed to load subscriptions: {e}; keeping legacy node references on disk");
            (SubscriptionNodeMap::new(), false)
        }
    };
    let migrated = migrate_settings_legacy_refs(&mut raw, &node_ids);
    match raw.try_into() {
        Ok(settings) => {
            if migrated && map_loaded {
                if let Err(e) = validate_for_save(&settings) {
                    log::warn!("{e}; keeping the settings file unchanged");
                } else {
                    save_settings(paths, &settings)?;
                }
            }
            Ok(settings)
        }
        Err(e) => Err(PersistenceError::CorruptConfig(e.to_string())),
    }
}

/// Reads only the persisted UI language without creating directories, moving
/// legacy references or rewriting the file.
///
/// Startup needs gettext initialized before any worker thread exists, and a
/// second launch that hands off to the running instance must not write.
pub fn load_settings_language(paths: &AppPaths) -> Result<Language, PersistenceError> {
    #[derive(serde::Deserialize)]
    struct LanguageOnly {
        #[serde(default)]
        language: Language,
    }

    let path = paths.settings_path();
    if !path.exists() {
        return Ok(Language::default());
    }
    let contents = read_file(&path)?;
    let raw: TomlValue =
        toml::from_str(&contents).map_err(|e| PersistenceError::CorruptConfig(e.to_string()))?;
    raw.try_into::<LanguageOnly>()
        .map(|settings| settings.language)
        .map_err(|e| PersistenceError::CorruptConfig(e.to_string()))
}

pub fn load_settings_or_default(paths: &AppPaths) -> AppSettings {
    match load_settings(paths) {
        Ok(s) => s,
        Err(PersistenceError::CorruptConfig(msg)) => {
            log::warn!("{msg}; using default settings");
            AppSettings::default()
        }
        Err(e) => {
            log::warn!("failed to load settings: {e}; using defaults");
            AppSettings::default()
        }
    }
}

pub(super) type SubscriptionNodeMap = HashMap<(Uuid, usize), Uuid>;

pub(super) fn load_subscription_node_map(
    paths: &AppPaths,
) -> Result<SubscriptionNodeMap, PersistenceError> {
    super::load_subscriptions(paths).map(|subscriptions| {
        subscriptions
            .into_iter()
            .flat_map(|subscription| {
                subscription
                    .nodes
                    .into_iter()
                    .enumerate()
                    .map(move |(idx, node)| ((subscription.id, idx), node.id))
            })
            .collect()
    })
}

fn migrate_settings_legacy_refs(raw: &mut TomlValue, node_ids: &SubscriptionNodeMap) -> bool {
    let Some(root) = raw.as_table_mut() else {
        return false;
    };
    let Some(last_success) = root.get_mut("last_success") else {
        return false;
    };
    let Some(last_success_table) = last_success.as_table_mut() else {
        return false;
    };
    let Some(node_ref) = last_success_table.get_mut("node_ref") else {
        return false;
    };

    match migrate_legacy_toml_subscription_ref(node_ref, node_ids) {
        RefMigration::Unchanged => false,
        RefMigration::Updated => true,
        RefMigration::DropParent => {
            root.remove("last_success");
            true
        }
    }
}

fn migrate_legacy_toml_subscription_ref(
    node_ref: &mut TomlValue,
    node_ids: &SubscriptionNodeMap,
) -> RefMigration {
    let Some(node_ref_table) = node_ref.as_table_mut() else {
        return RefMigration::Unchanged;
    };
    if node_ref_table.contains_key("node_id") {
        return RefMigration::Unchanged;
    }
    if node_ref_table.get("type").and_then(TomlValue::as_str) != Some("subscription") {
        return RefMigration::Unchanged;
    }

    let Some(subscription_id) = node_ref_table.get("subscription_id").and_then(toml_uuid) else {
        return RefMigration::DropParent;
    };
    let Some(node_index) = node_ref_table.get("node_index").and_then(toml_usize) else {
        return RefMigration::DropParent;
    };
    let Some(node_id) = node_ids.get(&(subscription_id, node_index)).copied() else {
        return RefMigration::DropParent;
    };

    node_ref_table.remove("node_index");
    node_ref_table.insert("node_id".into(), TomlValue::String(node_id.to_string()));
    RefMigration::Updated
}

fn toml_uuid(value: &TomlValue) -> Option<Uuid> {
    value.as_str().and_then(|value| Uuid::parse_str(value).ok())
}

fn toml_usize(value: &TomlValue) -> Option<usize> {
    value
        .as_integer()
        .and_then(|value| usize::try_from(value).ok())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::models::*;

    #[test]
    fn test_settings_save_load_roundtrip() {
        let (_tmp, paths) = super::super::test_paths();
        let settings = AppSettings {
            socks_port: 9999,
            language: Language::Russian,
            ..AppSettings::default()
        };

        save_settings(&paths, &settings).unwrap();
        let loaded = load_settings(&paths).unwrap();
        assert_eq!(settings, loaded);
    }

    #[test]
    fn save_settings_rejects_equal_proxy_ports() {
        let (_tmp, paths) = super::super::test_paths();
        let mut settings = AppSettings::default();
        settings.http_port = settings.socks_port;

        let result = save_settings(&paths, &settings);

        assert!(matches!(result, Err(PersistenceError::InvalidSettings(_))));
        assert!(!paths.settings_path().exists());
    }

    #[test]
    fn save_settings_rejects_ipv6_cidr_in_tun_address_v4() {
        let (_tmp, paths) = super::super::test_paths();
        let mut settings = AppSettings::default();
        settings.tun.enabled = true;
        settings.tun.address_v4 = "fd00::1/126".into();

        let result = save_settings(&paths, &settings);

        assert!(matches!(result, Err(PersistenceError::InvalidSettings(_))));
        assert!(!paths.settings_path().exists());
    }

    #[test]
    fn test_load_settings_missing_file_returns_default() {
        let (_tmp, paths) = super::super::test_paths();
        paths.ensure_dirs().unwrap();
        let loaded = load_settings(&paths).unwrap();
        assert_eq!(loaded, AppSettings::default());
    }

    #[test]
    fn test_load_settings_partial_dns_preserves_other_sections() {
        let (_tmp, paths) = super::super::test_paths();
        paths.ensure_dirs().unwrap();
        fs::write(
            paths.settings_path(),
            r#"
version = 1
socks_port = 9999
http_port = 1081
auto_update_subscriptions = true
subscription_update_interval_secs = 86400
auto_update_geodata = true
geodata_update_interval_secs = 604800
language = "russian"
minimize_to_tray = true
notifications_enabled = true
onboarding_complete = false

[backend]
backend_type = "xray"

[dns]

[[dns.servers]]
tag = "cloudflare"
protocol = "doh"
address = "1.1.1.1"
"#,
        )
        .unwrap();

        let loaded = load_settings(&paths).unwrap();
        assert_eq!(loaded.socks_port, 9999);
        assert_eq!(loaded.language, Language::Russian);
        assert_eq!(loaded.backend.backend_type, BackendType::Xray);
        assert!(!loaded.dns.enabled);
        assert_eq!(loaded.dns.servers.len(), 1);
    }

    #[test]
    fn test_corrupt_config_falls_back() {
        let (_tmp, paths) = super::super::test_paths();
        paths.ensure_dirs().unwrap();
        fs::write(paths.settings_path(), "invalid {{{{toml").unwrap();

        let loaded = load_settings_or_default(&paths);
        assert_eq!(loaded, AppSettings::default());
    }

    #[test]
    fn test_atomic_write_does_not_corrupt_on_overwrite() {
        let (_tmp, paths) = super::super::test_paths();
        let settings1 = AppSettings::default();
        save_settings(&paths, &settings1).unwrap();

        let settings2 = AppSettings {
            socks_port: 2222,
            ..AppSettings::default()
        };
        save_settings(&paths, &settings2).unwrap();

        let loaded = load_settings(&paths).unwrap();
        assert_eq!(loaded.socks_port, 2222);
    }

    #[test]
    fn test_load_settings_migrates_legacy_last_success_subscription_ref() {
        let (_tmp, paths) = super::super::test_paths();
        let mut subscription =
            crate::models::Subscription::new_from_url("Migrated", "https://example.com/sub");
        subscription.nodes = vec![
            SubscriptionNode::new(ProxyNode::Vless(VlessConfig {
                address: "one.example.com".into(),
                port: 443,
                uuid: "node-1".into(),
                encryption: None,
                flow: None,
                transport: TransportSettings::Tcp,
                tls: None,
                remark: None,
            })),
            SubscriptionNode::new(ProxyNode::Vless(VlessConfig {
                address: "two.example.com".into(),
                port: 443,
                uuid: "node-2".into(),
                encryption: None,
                flow: None,
                transport: TransportSettings::Tcp,
                tls: None,
                remark: None,
            })),
        ];
        let expected_node_id = subscription.nodes[1].id;
        super::super::save_subscriptions(&paths, std::slice::from_ref(&subscription)).unwrap();

        let settings = format!(
            "version = 1\nsocks_port = 1080\nhttp_port = 1081\nauto_update_subscriptions = true\nsubscription_update_interval_secs = 86400\nauto_update_geodata = true\ngeodata_update_interval_secs = 604800\nlanguage = \"english\"\nminimize_to_tray = true\nnotifications_enabled = true\nonboarding_complete = false\nauto_resolve_strategy = \"last-successful\"\n[backend]\nbackend_type = \"xray\"\n[dns]\nenabled = false\n[last_success]\nconnected_at = 2025-01-01T00:00:00Z\n[last_success.node_ref]\ntype = \"subscription\"\nsubscription_id = \"{}\"\nnode_index = 1\n",
            subscription.id
        );
        paths.ensure_dirs().unwrap();
        fs::write(paths.settings_path(), settings).unwrap();

        let loaded = load_settings(&paths).unwrap();

        assert_eq!(
            loaded.last_success,
            Some(LastSuccessMetadata {
                node_ref: ConnectionNodeRef::Subscription {
                    subscription_id: subscription.id,
                    node_id: expected_node_id,
                },
                connected_at: "2025-01-01T00:00:00Z"
                    .parse::<chrono::DateTime<chrono::Utc>>()
                    .unwrap(),
            })
        );
    }

    fn migration_subscription() -> Subscription {
        let mut subscription =
            crate::models::Subscription::new_from_url("Migrated", "https://example.com/sub");
        subscription.nodes = vec![
            SubscriptionNode::new(ProxyNode::Vless(VlessConfig {
                address: "one.example.com".into(),
                port: 443,
                uuid: "node-1".into(),
                encryption: None,
                flow: None,
                transport: TransportSettings::Tcp,
                tls: None,
                remark: None,
            })),
            SubscriptionNode::new(ProxyNode::Vless(VlessConfig {
                address: "two.example.com".into(),
                port: 443,
                uuid: "node-2".into(),
                encryption: None,
                flow: None,
                transport: TransportSettings::Tcp,
                tls: None,
                remark: None,
            })),
        ];
        subscription
    }

    fn legacy_settings_toml(subscription: &Subscription, extra_sections: &str) -> String {
        format!(
            "version = 1\n\
             socks_port = 1080\n\
             http_port = 1081\n\
             auto_update_subscriptions = true\n\
             subscription_update_interval_secs = 86400\n\
             auto_update_geodata = true\n\
             geodata_update_interval_secs = 604800\n\
             language = \"english\"\n\
             minimize_to_tray = true\n\
             notifications_enabled = true\n\
             onboarding_complete = false\n\
             [backend]\n\
             backend_type = \"xray\"\n\
             [dns]\n\
             enabled = false\n\
             [last_success]\n\
             connected_at = 2025-01-01T00:00:00Z\n\
             [last_success.node_ref]\n\
             type = \"subscription\"\n\
             subscription_id = \"{}\"\n\
             node_index = 1\n\
             {}",
            subscription.id, extra_sections
        )
    }

    #[test]
    fn unsupported_keepalive_remains_repairable_without_overwriting_settings() {
        let (_tmp, paths) = super::super::test_paths();
        paths.ensure_dirs().unwrap();
        let original = toml::to_string(&AppSettings {
            tcp_keepalive_secs: 32_768,
            ..AppSettings::default()
        })
        .unwrap();
        fs::write(paths.settings_path(), &original).unwrap();
        let mut settings = load_settings(&paths).unwrap();
        assert_eq!(settings.tcp_keepalive_secs, 32_768);
        assert!(matches!(
            save_settings(&paths, &settings),
            Err(PersistenceError::InvalidSettings(_))
        ));
        assert_eq!(fs::read_to_string(paths.settings_path()).unwrap(), original);
        settings.tcp_keepalive_secs = 32_767;
        save_settings(&paths, &settings).unwrap();
        assert_eq!(load_settings(&paths).unwrap().tcp_keepalive_secs, 32_767);
    }

    #[test]
    fn test_save_settings_rejects_invalid_antidpi_and_keeps_file() {
        let (_tmp, paths) = super::super::test_paths();
        paths.ensure_dirs().unwrap();
        let original = "version = 1\nsocks_port = 1080\n";
        fs::write(paths.settings_path(), original).unwrap();

        let prefix = "fake:sni=";
        let long_chain = format!(
            "{prefix}{}",
            "a".repeat(MAX_ANTIDPI_STRATEGY_LEN + 1 - prefix.len())
        );
        let settings = AppSettings {
            antidpi: AntiDpiConfig {
                enabled: true,
                queue: 0,
                strategies: (0..MAX_ANTIDPI_STRATEGIES)
                    .map(|i| format!("disorder:pos={i}"))
                    .chain(std::iter::once(long_chain))
                    .collect(),
                hostlist_path: Some("   ".into()),
                domains: Vec::new(),
            },
            ..AppSettings::default()
        };

        let PersistenceError::InvalidSettings(msg) = save_settings(&paths, &settings).unwrap_err()
        else {
            panic!("expected InvalidSettings");
        };
        assert!(msg.contains("queue must be between 1 and 65535"), "{msg}");
        assert_eq!(fs::read_to_string(paths.settings_path()).unwrap(), original);

        // On untouched paths the rejection must precede directory creation.
        let (_tmp_fresh, fresh) = super::super::test_paths();
        let err = save_settings(&fresh, &settings).unwrap_err();
        assert!(matches!(err, PersistenceError::InvalidSettings(_)));
        assert!(!fresh.config_dir().exists());
    }

    #[test]
    fn test_save_settings_valid_antidpi_round_trips() {
        let (_tmp, paths) = super::super::test_paths();
        let settings = AppSettings {
            antidpi: AntiDpiConfig {
                enabled: true,
                queue: u16::MAX,
                strategies: (0..MAX_ANTIDPI_STRATEGIES)
                    .map(|i| format!("fake:blob=tls:sni=h{i}.example.com:tcp_seq=10000"))
                    .collect(),
                hostlist_path: Some("/etc/v2ray-rs/hosts.txt".into()),
                domains: vec!["example.com".into()],
            },
            ..AppSettings::default()
        };

        save_settings(&paths, &settings).unwrap();
        let loaded = load_settings(&paths).unwrap();
        assert_eq!(loaded.antidpi, settings.antidpi);
    }

    #[test]
    fn test_load_settings_normalizes_valid_inline_domains_and_preserves_invalid_edits() {
        let (_tmp, paths) = super::super::test_paths();
        let valid = AppSettings {
            antidpi: AntiDpiConfig {
                enabled: true,
                hostlist_path: Some("/example/hosts.txt".into()),
                domains: vec![" Example.COM. ".into()],
                ..AntiDpiConfig::default()
            },
            ..AppSettings::default()
        };
        save_settings(&paths, &valid).unwrap();
        let loaded = load_settings(&paths).unwrap();
        assert_eq!(loaded.antidpi.domains, ["example.com"]);
        assert_eq!(loaded.antidpi.hostlist_path, valid.antidpi.hostlist_path);

        for domain in ["https://example.com", "example.com"] {
            let mut edited = valid.clone();
            edited.antidpi.domains.push(domain.into());
            let manual_edit = toml::to_string(&edited).unwrap();
            fs::write(paths.settings_path(), &manual_edit).unwrap();

            let loaded = load_settings(&paths).unwrap();
            assert!(loaded.antidpi.enabled);
            assert_eq!(loaded.antidpi.domains, edited.antidpi.domains);
            assert!(matches!(
                save_settings(&paths, &loaded),
                Err(PersistenceError::InvalidSettings(_))
            ));
            assert_eq!(
                fs::read_to_string(paths.settings_path()).unwrap(),
                manual_edit
            );
        }
    }

    #[test]
    fn test_load_settings_keeps_file_when_migrated_antidpi_is_invalid() {
        let (_tmp, paths) = super::super::test_paths();
        let subscription = migration_subscription();
        super::super::save_subscriptions(&paths, std::slice::from_ref(&subscription)).unwrap();

        let legacy =
            legacy_settings_toml(&subscription, "\n[antidpi]\nenabled = true\nqueue = 0\n");
        paths.ensure_dirs().unwrap();
        fs::write(paths.settings_path(), &legacy).unwrap();

        let loaded = load_settings(&paths).unwrap();
        assert_eq!(loaded.antidpi.queue, 0);
        assert!(loaded.last_success.is_some());
        assert_eq!(fs::read_to_string(paths.settings_path()).unwrap(), legacy);
    }

    #[test]
    fn test_load_settings_rewrites_migrated_file_once() {
        let (_tmp, paths) = super::super::test_paths();
        let subscription = migration_subscription();
        super::super::save_subscriptions(&paths, std::slice::from_ref(&subscription)).unwrap();

        let legacy = legacy_settings_toml(&subscription, "");
        paths.ensure_dirs().unwrap();
        fs::write(paths.settings_path(), &legacy).unwrap();

        let first = load_settings(&paths).unwrap();
        assert!(first.last_success.is_some());
        let rewritten = fs::read_to_string(paths.settings_path()).unwrap();
        assert_ne!(rewritten, legacy, "migrated file must be rewritten");
        assert!(rewritten.contains("node_id = \""));

        load_settings(&paths).unwrap();
        let after_second_load = fs::read_to_string(paths.settings_path()).unwrap();
        assert_eq!(after_second_load, rewritten, "second load must not rewrite");
    }

    #[test]
    fn test_load_settings_language_reads_legacy_file_without_rewriting_it() {
        let (_tmp, paths) = super::super::test_paths();
        let subscription = migration_subscription();
        super::super::save_subscriptions(&paths, std::slice::from_ref(&subscription)).unwrap();

        let legacy = legacy_settings_toml(&subscription, "");
        paths.ensure_dirs().unwrap();
        fs::write(paths.settings_path(), &legacy).unwrap();

        assert_eq!(load_settings_language(&paths).unwrap(), Language::English);
        assert_eq!(fs::read_to_string(paths.settings_path()).unwrap(), legacy);
    }

    #[test]
    fn load_settings_keeps_legacy_last_success_when_subscriptions_are_unreadable() {
        let (_tmp, paths) = super::super::test_paths();
        let subscription = migration_subscription();
        let original = legacy_settings_toml(&subscription, "");
        paths.ensure_dirs().unwrap();
        fs::write(paths.settings_path(), &original).unwrap();
        fs::write(paths.subscriptions_path(), "{ not json").unwrap();

        let loaded = load_settings(&paths).unwrap();

        assert!(loaded.last_success.is_none());
        assert_eq!(fs::read_to_string(paths.settings_path()).unwrap(), original);
    }

    #[test]
    fn test_load_settings_language_defaults_without_a_file() {
        let (_tmp, paths) = super::super::test_paths();

        assert_eq!(load_settings_language(&paths).unwrap(), Language::English);
        assert!(!paths.settings_path().exists());
    }

    #[test]
    fn save_settings_refuses_invalid_dns_detour_while_load_preserves_it() {
        let (_tmp, paths) = super::super::test_paths();
        let valid = AppSettings::default();
        save_settings(&paths, &valid).unwrap();
        let original = fs::read_to_string(paths.settings_path()).unwrap();

        let mut invalid = valid;
        invalid.dns.servers[0].detour = Some("bogus".to_string());
        assert!(save_settings(&paths, &invalid).is_err());
        assert_eq!(fs::read_to_string(paths.settings_path()).unwrap(), original);

        let raw = toml::to_string_pretty(&invalid).unwrap();
        fs::write(paths.settings_path(), &raw).unwrap();
        let loaded = load_settings(&paths).unwrap();
        assert_eq!(loaded.dns.servers[0].detour.as_deref(), Some("bogus"));
    }
}
