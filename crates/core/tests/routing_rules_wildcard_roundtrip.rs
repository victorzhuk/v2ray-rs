#![cfg(feature = "test-utils")]

use v2ray_rs_core::models::{RoutingRuleSet, RuleMatch, ValidationError};
use v2ray_rs_core::persistence::{AppPaths, load_routing_rules, save_routing_rules};
use v2ray_rs_core::profile::AppProfile;

const WILDCARD_RULES_JSON: &str = r#"{"rules":[{"id":"00000000-0000-0000-0000-000000000001","match_condition":{"type":"domain_keyword","keyword":"*.ru"},"action":"direct","enabled":true}]}"#;

fn stored_wildcard_set() -> RoutingRuleSet {
    serde_json::from_str(WILDCARD_RULES_JSON).unwrap()
}

#[test]
fn stored_wildcard_keyword_rule_loads_and_roundtrips() {
    let tmp = tempfile::TempDir::new().unwrap();
    let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
    paths.ensure_dirs().unwrap();

    let original = stored_wildcard_set();

    save_routing_rules(&paths, &original).unwrap();
    let loaded = load_routing_rules(&paths).unwrap();
    assert_eq!(loaded, original);
    assert_eq!(
        loaded.rules()[0].match_condition,
        RuleMatch::DomainKeyword {
            keyword: "*.ru".into()
        }
    );

    let mut target = RoutingRuleSet::new();
    assert_eq!(
        target.add_validated(loaded.rules()[0].clone()),
        Err(ValidationError::WildcardDomainKeyword("*.ru".into()))
    );

    save_routing_rules(&paths, &loaded).unwrap();
    let reloaded = load_routing_rules(&paths).unwrap();
    assert_eq!(reloaded, original);
}

#[test]
fn stored_wildcard_json_loads_unchanged() {
    let tmp = tempfile::TempDir::new().unwrap();
    let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
    paths.ensure_dirs().unwrap();

    let set = stored_wildcard_set();
    save_routing_rules(&paths, &set).unwrap();
    let loaded = load_routing_rules(&paths).unwrap();
    assert_eq!(loaded, set);
    assert_eq!(
        loaded.rules()[0].match_condition,
        RuleMatch::DomainKeyword {
            keyword: "*.ru".into()
        }
    );
}

#[test]
fn missing_file_loads_empty() {
    let tmp = tempfile::TempDir::new().unwrap();
    let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
    paths.ensure_dirs().unwrap();
    let loaded = load_routing_rules(&paths).unwrap();
    assert!(loaded.rules().is_empty());
}
