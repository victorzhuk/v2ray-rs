use crate::models::RoutingRuleSet;

use super::{AppPaths, PersistenceError, read_file, write_when_changed};

pub fn save_routing_rules(
    paths: &AppPaths,
    rules: &RoutingRuleSet,
) -> Result<(), PersistenceError> {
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
    let mut seen = std::collections::HashSet::new();
    for rule in rules.rules() {
        if !seen.insert(rule.id) {
            return Err(PersistenceError::CorruptConfig(format!(
                "duplicate routing rule id {}",
                rule.id
            )));
        }
    }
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
    fn test_load_routing_rules_missing_file() {
        let (_tmp, paths) = super::super::test_paths();
        paths.ensure_dirs().unwrap();
        let loaded = load_routing_rules(&paths).unwrap();
        assert!(loaded.rules().is_empty());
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
