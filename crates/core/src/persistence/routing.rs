use crate::models::RoutingRuleSet;

use super::{AppPaths, PersistenceError, read_file, write_when_changed};

fn validate_duplicate_rule_ids(rules: &RoutingRuleSet) -> Result<(), PersistenceError> {
    let mut seen = std::collections::HashSet::new();
    for rule in rules.rules() {
        if !seen.insert(rule.id) {
            return Err(PersistenceError::CorruptConfig(format!(
                "duplicate routing rule id {}",
                rule.id
            )));
        }
    }
    Ok(())
}

pub fn save_routing_rules(
    paths: &AppPaths,
    rules: &RoutingRuleSet,
) -> Result<(), PersistenceError> {
    validate_duplicate_rule_ids(rules)?;
    paths.ensure_dirs()?;
    let json = serde_json::to_string_pretty(rules)?;
    write_when_changed(&paths.routing_rules_path(), json.as_bytes())
}

pub fn load_routing_rules(paths: &AppPaths) -> Result<RoutingRuleSet, PersistenceError> {
    let path = paths.routing_rules_path();
    if !path.exists() {
        return Ok(RoutingRuleSet::new());
    }
    let contents = read_file(&path)?;
    let rules: RoutingRuleSet = serde_json::from_str(&contents)?;
    validate_duplicate_rule_ids(&rules)?;
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::*;
    use uuid::Uuid;

    #[test]
    fn test_routing_rules_save_load_roundtrip() {
        let (_tmp, paths) = super::super::test_paths();
        let mut rules = RoutingRuleSet::new();
        rules
            .add_validated(RoutingRule {
                id: Uuid::new_v4(),
                match_condition: RuleMatch::GeoIp {
                    country_code: "RU".into(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            })
            .unwrap();

        save_routing_rules(&paths, &rules).unwrap();
        let loaded = load_routing_rules(&paths).unwrap();

        assert_eq!(rules.rules().len(), loaded.rules().len());
        assert_eq!(
            rules.rules()[0].match_condition,
            loaded.rules()[0].match_condition
        );
    }

    #[test]
    fn save_routing_rules_skips_an_unchanged_set() {
        use std::os::unix::fs::MetadataExt;

        let (_tmp, paths) = super::super::test_paths();
        let mut rules = RoutingRuleSet::new();
        rules
            .add_validated(RoutingRule {
                id: Uuid::new_v4(),
                match_condition: RuleMatch::GeoIp {
                    country_code: "RU".into(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            })
            .unwrap();
        let path = paths.routing_rules_path();

        save_routing_rules(&paths, &rules).unwrap();
        let first = std::fs::metadata(&path).unwrap().ino();
        save_routing_rules(&paths, &rules).unwrap();
        let second = std::fs::metadata(&path).unwrap().ino();

        assert_eq!(first, second);
    }

    #[test]
    fn save_routing_rules_replaces_permissive_unchanged_file() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let (_tmp, paths) = super::super::test_paths();
        let mut rules = RoutingRuleSet::new();
        rules
            .add_validated(RoutingRule {
                id: Uuid::new_v4(),
                match_condition: RuleMatch::GeoIp {
                    country_code: "RU".into(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            })
            .unwrap();
        let path = paths.routing_rules_path();

        save_routing_rules(&paths, &rules).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let first = std::fs::metadata(&path).unwrap().ino();

        save_routing_rules(&paths, &rules).unwrap();

        let metadata = std::fs::metadata(&path).unwrap();
        assert_ne!(metadata.ino(), first);
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn save_routing_rules_replaces_symlink_without_chmod_of_target() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let (tmp, paths) = super::super::test_paths();
        let mut rules = RoutingRuleSet::new();
        rules
            .add_validated(RoutingRule {
                id: Uuid::new_v4(),
                match_condition: RuleMatch::GeoIp {
                    country_code: "RU".into(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            })
            .unwrap();
        paths.ensure_dirs().unwrap();
        let external = tmp.path().join("external_routing.json");
        std::fs::write(&external, serde_json::to_string_pretty(&rules).unwrap()).unwrap();
        std::fs::set_permissions(&external, std::fs::Permissions::from_mode(0o644)).unwrap();
        let external_inode = std::fs::metadata(&external).unwrap().ino();
        let path = paths.routing_rules_path();
        std::os::unix::fs::symlink(&external, &path).unwrap();

        save_routing_rules(&paths, &rules).unwrap();

        let metadata = std::fs::symlink_metadata(&path).unwrap();
        assert!(metadata.file_type().is_file());
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        let external_metadata = std::fs::metadata(&external).unwrap();
        assert_eq!(external_metadata.ino(), external_inode);
        assert_eq!(external_metadata.permissions().mode() & 0o777, 0o644);
    }

    #[test]
    fn test_load_routing_rules_missing_file() {
        let (_tmp, paths) = super::super::test_paths();
        paths.ensure_dirs().unwrap();
        let loaded = load_routing_rules(&paths).unwrap();
        assert!(loaded.rules().is_empty());
    }

    #[test]
    fn save_routing_rules_rejects_duplicate_ids_without_replacing_file() {
        let (_tmp, paths) = super::super::test_paths();
        let id = Uuid::new_v4();
        let mut rules = RoutingRuleSet::new();
        for (country_code, action) in [("RU", RuleAction::Direct), ("US", RuleAction::Proxy)] {
            rules
                .add_validated(RoutingRule {
                    id: Uuid::new_v4(),
                    match_condition: RuleMatch::GeoIp {
                        country_code: country_code.into(),
                    },
                    action,
                    enabled: true,
                    group: None,
                    via_node: None,
                })
                .unwrap();
        }
        save_routing_rules(&paths, &rules).unwrap();
        let path = paths.routing_rules_path();
        let before = std::fs::read_to_string(&path).unwrap();

        rules.rules_mut()[1].id = id;
        rules.rules_mut()[0].id = id;
        let result = save_routing_rules(&paths, &rules);
        assert!(matches!(result, Err(PersistenceError::CorruptConfig(_))));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn load_routing_rules_rejects_duplicate_ids() {
        let (_tmp, paths) = super::super::test_paths();
        paths.ensure_dirs().unwrap();
        let id = Uuid::new_v4();
        let raw = serde_json::json!({
            "rules": [
                {
                    "id": id,
                    "match_condition": { "type": "geo_ip", "country_code": "RU" },
                    "action": "direct",
                    "enabled": true
                },
                {
                    "id": id,
                    "match_condition": { "type": "geo_ip", "country_code": "US" },
                    "action": "proxy",
                    "enabled": true
                }
            ]
        });
        std::fs::write(
            paths.routing_rules_path(),
            serde_json::to_string_pretty(&raw).unwrap(),
        )
        .unwrap();

        let result = load_routing_rules(&paths);
        assert!(matches!(result, Err(PersistenceError::CorruptConfig(_))));
    }
}
