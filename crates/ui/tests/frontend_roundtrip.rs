use tempfile::TempDir;
use uuid::Uuid;
use v2ray_rs_core::instance::{
    CURRENT_SCHEMA_VERSION, CompatibilityResult, InstanceLock, InstanceStamp, check_compatibility,
};
use v2ray_rs_core::models::{
    AppSettings, Language, ManualNode, ProxyNode, RoutingRule, RoutingRuleSet, RuleAction,
    RuleMatch, Subscription, SubscriptionNode, SubscriptionSource, TransportSettings, VlessConfig,
};
use v2ray_rs_core::persistence::{self, AppPaths};
use v2ray_rs_core::profile::AppProfile;
use v2ray_rs_ui::WorkspaceStore;

fn sample_vless(name: &str, address: &str, port: u16) -> ProxyNode {
    ProxyNode::Vless(VlessConfig {
        address: address.to_string(),
        port,
        uuid: Uuid::new_v4().to_string(),
        flow: None,
        encryption: Some("none".to_string()),
        transport: TransportSettings::Tcp,
        tls: None,
        remark: Some(name.to_string()),
    })
}

/// Sequential GTK -> GPUI -> GTK profile compatibility and rollback rehearsal.
///
/// Proves that shared on-disk settings, subscriptions, manual nodes, routing
/// rules, stable IDs, untouched settings fields, instance stamps, and exclusive
/// profile locks round-trip cleanly across frontend handoffs.
#[test]
fn sequential_gtk_gpui_gtk_profile_roundtrip_and_lock_release() {
    let dir = TempDir::new().expect("tempdir");
    let paths = AppPaths::for_profile_in(AppProfile::Production, dir.path());
    paths.ensure_dirs().expect("ensure dirs");

    let sub_id = Uuid::new_v4();
    let node_id = Uuid::new_v4();
    let manual_id = Uuid::new_v4();
    let rule_id = Uuid::new_v4();
    let rule = RoutingRule {
        id: rule_id,
        match_condition: RuleMatch::Domain {
            pattern: "example.org".to_string(),
        },
        action: RuleAction::Proxy,
        enabled: true,
        group: Some("gtk-seed".to_string()),
        via_node: None,
    };

    // Step 1: GTK session seeds profile, edits settings/data, and exits cleanly.
    {
        let lock = InstanceLock::acquire_daemon(&paths).expect("gtk acquire lock");
        let mut stamp = InstanceStamp::load_or_create(&paths).expect("gtk load stamp");
        assert_eq!(
            check_compatibility(&stamp, paths.profile()),
            CompatibilityResult::Match
        );
        stamp.update_started(&paths).expect("gtk update stamp");

        let settings = AppSettings {
            socks_port: 10910,
            http_port: 10911,
            language: Language::Russian,
            ..Default::default()
        };
        persistence::save_settings(&paths, &settings).expect("gtk save settings");

        let sub = Subscription {
            id: sub_id,
            name: "Primary Sub".to_string(),
            source: SubscriptionSource::File {
                path: "/tmp/sub.txt".to_string(),
            },
            enabled: true,
            last_updated: None,
            nodes: vec![SubscriptionNode {
                id: node_id,
                node: sample_vless("Alpha", "198.51.100.1", 443),
                enabled: true,
                last_latency_ms: None,
                last_real_delay_ms: None,
            }],
            auto_update_interval_secs: None,
            imported_profile: None,
            use_imported_profile: false,
        };
        persistence::save_subscriptions(&paths, &[sub]).expect("gtk save subs");

        let manual = ManualNode::with_id(
            manual_id,
            sample_vless("Manual One", "198.51.100.2", 8443),
            true,
        );
        persistence::save_manual_nodes(&paths, &[manual]).expect("gtk save manual");

        let mut rules = RoutingRuleSet::new();
        rules.add_validated(rule).expect("add rule");
        persistence::save_routing_rules(&paths, &rules).expect("gtk save rules");

        drop(lock);
    }

    // Step 2: GPUI session opens same profile, confirms lock released, mutates
    // one field and adds one routing rule while keeping untouched values/IDs.
    {
        let lock = InstanceLock::acquire_daemon(&paths).expect("gpui acquire lock after gtk exit");
        let mut stamp = InstanceStamp::load_or_create(&paths).expect("gpui load stamp");
        assert_eq!(
            check_compatibility(&stamp, paths.profile()),
            CompatibilityResult::Match
        );
        stamp.update_started(&paths).expect("gpui update stamp");

        let store = WorkspaceStore::new(paths.clone());
        let mut settings = store.load_settings().expect("gpui load settings");
        assert_eq!(settings.socks_port, 10910);
        assert_eq!(settings.http_port, 10911);
        assert_eq!(settings.language, Language::Russian);

        let subs = store.load_subscriptions().expect("gpui load subs");
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].id, sub_id);
        assert_eq!(subs[0].nodes[0].id, node_id);

        let manuals = store.load_manual_nodes().expect("gpui load manuals");
        assert_eq!(manuals.len(), 1);
        assert_eq!(manuals[0].id, manual_id);

        settings.socks_port = 10920;
        persistence::save_settings(&paths, &settings).expect("gpui save settings");

        let mut rules = store.load_routing_rules().expect("gpui load rules");
        assert_eq!(rules.rules().len(), 1);
        assert_eq!(rules.rules()[0].id, rule_id);
        let gpui_rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::IpCidr {
                cidr: "203.0.113.0/24".parse().expect("valid cidr"),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: Some("gpui-edit".to_string()),
            via_node: None,
        };
        rules.add_validated(gpui_rule).expect("gpui add rule");
        persistence::save_routing_rules(&paths, &rules).expect("gpui save rules");

        drop(lock);
    }

    // Step 3: GTK rollback session reopens the profile, verifies lock release,
    // GPUI edits preserved, untouched fields intact, and all IDs stable.
    {
        let _lock = InstanceLock::acquire_daemon(&paths).expect("gtk rollback acquire lock");
        let stamp = InstanceStamp::load_or_create(&paths).expect("gtk rollback load stamp");
        assert_eq!(
            check_compatibility(&stamp, paths.profile()),
            CompatibilityResult::Match
        );

        let store = WorkspaceStore::new(paths.clone());
        let settings = store.load_settings().expect("rollback load settings");
        assert_eq!(settings.socks_port, 10920);
        assert_eq!(settings.http_port, 10911);
        assert_eq!(settings.language, Language::Russian);

        let subs = store.load_subscriptions().expect("rollback load subs");
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].id, sub_id);
        assert_eq!(subs[0].nodes[0].id, node_id);

        let manuals = store.load_manual_nodes().expect("rollback load manuals");
        assert_eq!(manuals.len(), 1);
        assert_eq!(manuals[0].id, manual_id);

        let rules = store.load_routing_rules().expect("rollback load rules");
        assert_eq!(rules.rules().len(), 2);
        assert_eq!(rules.rules()[0].id, rule_id);
        assert_eq!(rules.rules()[0].group.as_deref(), Some("gtk-seed"));
        assert_eq!(rules.rules()[1].group.as_deref(), Some("gpui-edit"));
    }
}

/// A deliberately incompatible profile fixture must be rejected so rollback
/// safety regressions block promotion.
#[test]
fn incompatible_profile_fixture_is_rejected() {
    let dir = TempDir::new().expect("tempdir");
    let paths = AppPaths::for_profile_in(AppProfile::Production, dir.path());
    paths.ensure_dirs().expect("ensure dirs");

    let mut too_new = InstanceStamp::new(paths.profile(), &paths.profile().app_id());
    too_new.schema_version = CURRENT_SCHEMA_VERSION + 1;
    std::fs::write(
        paths.instance_stamp_path(),
        serde_json::to_vec_pretty(&too_new).expect("serialize stamp"),
    )
    .expect("write stamp");

    let loaded = InstanceStamp::load_or_create(&paths).expect("load future stamp");
    assert_eq!(
        check_compatibility(&loaded, paths.profile()),
        CompatibilityResult::TooNew
    );

    let wrong_profile =
        InstanceStamp::new(&AppProfile::Development, &AppProfile::Development.app_id());
    assert_eq!(
        check_compatibility(&wrong_profile, paths.profile()),
        CompatibilityResult::IncompatibleProfile
    );
}
