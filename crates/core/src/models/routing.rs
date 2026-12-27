use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::resolve::ConnectionNodeRef;
use super::validation::{ValidationError, validate_rule_match};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingRule {
    pub id: Uuid,
    pub match_condition: RuleMatch,
    pub action: RuleAction,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Sends this rule's traffic through a specific node instead of the one the
    /// connection was established on. Only meaningful with `RuleAction::Proxy`;
    /// a node that no longer resolves falls back to the connected one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_node: Option<ConnectionNodeRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuleMatch {
    GeoIp { country_code: String },
    GeoSite { category: String },
    Domain { pattern: String },
    DomainKeyword { keyword: String },
    DomainFull { domain: String },
    IpCidr { cidr: IpNet },
    Protocol { name: String },
    Port { spec: String },
    Network { spec: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleAction {
    Proxy,
    Direct,
    Block,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingRuleSet {
    rules: Vec<RoutingRule>,
}

impl RoutingRuleSet {
    pub fn new() -> Self {
        Self { rules: Vec::new() }
    }

    fn has_rule_id(&self, id: &Uuid) -> bool {
        self.rules.iter().any(|rule| rule.id == *id)
    }

    pub fn remove(&mut self, id: &Uuid) -> Option<RoutingRule> {
        if let Some(pos) = self.rules.iter().position(|r| r.id == *id) {
            Some(self.rules.remove(pos))
        } else {
            None
        }
    }

    pub fn move_rule(&mut self, from: usize, to: usize) -> bool {
        if from == to || from >= self.rules.len() || to >= self.rules.len() {
            return false;
        }
        let rule = self.rules.remove(from);
        self.rules.insert(to, rule);
        true
    }

    pub fn runs(&self) -> Vec<Vec<Uuid>> {
        let mut runs: Vec<Vec<Uuid>> = Vec::new();
        let mut current_group: Option<&Option<String>> = None;
        for rule in &self.rules {
            if current_group == Some(&rule.group) {
                if let Some(run) = runs.last_mut() {
                    run.push(rule.id);
                }
            } else {
                current_group = Some(&rule.group);
                runs.push(vec![rule.id]);
            }
        }
        runs
    }

    pub fn run_of(&self, id: &Uuid) -> Option<Vec<Uuid>> {
        self.runs().into_iter().find(|run| run.contains(id))
    }

    pub fn move_row_within_run(
        &mut self,
        row: &Uuid,
        run: &[Uuid],
        target: &Uuid,
        before: bool,
    ) -> bool {
        if row == target || !run.contains(row) || !run.contains(target) {
            return false;
        }
        let Some(current_run) = self.run_of(row) else {
            return false;
        };
        if current_run != run {
            return false;
        }
        let Some(from_global) = self.rules.iter().position(|r| r.id == *row) else {
            return false;
        };
        let rule = self.rules.remove(from_global);
        let Some(target_global) = self.rules.iter().position(|r| r.id == *target) else {
            self.rules.insert(from_global, rule);
            return false;
        };
        let insert_at = if before {
            target_global
        } else {
            target_global + 1
        };
        self.rules.insert(insert_at, rule);
        true
    }

    pub fn move_run(&mut self, source: &[Uuid], target: &[Uuid], before: bool) -> bool {
        if source.is_empty() || target.is_empty() || source == target {
            return false;
        }
        if source.iter().any(|id| target.contains(id)) {
            return false;
        }
        let runs = self.runs();
        let Some(source_run) = runs.iter().position(|run| run.as_slice() == source) else {
            return false;
        };
        let Some(target_run) = runs.iter().position(|run| run.as_slice() == target) else {
            return false;
        };
        if source_run == target_run {
            return false;
        }
        let run_start = |run_index: usize| runs[..run_index].iter().map(Vec::len).sum::<usize>();
        let source_start = run_start(source_run);
        let source_end = source_start + source.len();
        let target_start = run_start(target_run);
        let target_end = target_start + target.len();
        let duplicated_outside = |ids: &[Uuid], start: usize, end: usize| {
            self.rules
                .iter()
                .enumerate()
                .any(|(idx, rule)| (idx < start || idx >= end) && ids.contains(&rule.id))
        };
        if duplicated_outside(source, source_start, source_end)
            || duplicated_outside(target, target_start, target_end)
        {
            return false;
        }
        let removed: Vec<RoutingRule> = self.rules.drain(source_start..source_end).collect();
        let target_after_removal = if source_end <= target_start {
            target_start - source.len()
        } else {
            target_start
        };
        let insert_at = if before {
            target_after_removal
        } else {
            target_after_removal + target.len()
        };
        self.rules.splice(insert_at..insert_at, removed);
        true
    }

    pub fn remove_group(&mut self, group: &str) -> usize {
        let before = self.rules.len();
        self.rules
            .retain(|rule| rule.group.as_deref() != Some(group));
        before - self.rules.len()
    }

    pub fn group_rule_count(&self, group: &str) -> usize {
        self.rules
            .iter()
            .filter(|rule| rule.group.as_deref() == Some(group))
            .count()
    }

    pub fn rules(&self) -> &[RoutingRule] {
        &self.rules
    }

    pub fn rules_mut(&mut self) -> &mut [RoutingRule] {
        &mut self.rules
    }

    pub fn enabled_rules(&self) -> impl Iterator<Item = &RoutingRule> {
        self.rules.iter().filter(|r| r.enabled)
    }

    pub fn apply_preset(
        &mut self,
        preset: &crate::models::presets::Preset,
    ) -> Result<(), ValidationError> {
        let mut pending = Vec::new();
        for rule in preset.rules() {
            validate_rule_match(&rule.match_condition)?;
            let already_exists = self
                .rules
                .iter()
                .chain(pending.iter())
                .any(|r| r.match_condition == rule.match_condition);
            if already_exists {
                continue;
            }
            let id_taken = self
                .rules
                .iter()
                .chain(pending.iter())
                .any(|r| r.id == rule.id);
            if id_taken {
                return Err(ValidationError::DuplicateRuleId(rule.id));
            }
            pending.push(rule);
        }
        self.rules.extend(pending);
        Ok(())
    }

    pub fn add_validated(&mut self, rule: RoutingRule) -> Result<(), ValidationError> {
        validate_rule_match(&rule.match_condition)?;
        if self.has_rule_id(&rule.id) {
            return Err(ValidationError::DuplicateRuleId(rule.id));
        }
        self.rules.push(rule);
        Ok(())
    }

    pub fn add_at(&mut self, index: usize, rule: RoutingRule) -> Result<(), ValidationError> {
        validate_rule_match(&rule.match_condition)?;
        if index > self.rules.len() {
            return Err(ValidationError::IndexOutOfBounds(index));
        }
        if self.has_rule_id(&rule.id) {
            return Err(ValidationError::DuplicateRuleId(rule.id));
        }
        self.rules.insert(index, rule);
        Ok(())
    }

    pub fn edit_rule(
        &mut self,
        id: &Uuid,
        match_condition: Option<RuleMatch>,
        action: Option<RuleAction>,
    ) -> Result<bool, ValidationError> {
        if let Some(rule) = self.rules.iter_mut().find(|r| r.id == *id) {
            if let Some(new_match) = match_condition {
                validate_rule_match(&new_match)?;
                rule.match_condition = new_match;
            }
            if let Some(new_action) = action {
                rule.action = new_action;
                if new_action != RuleAction::Proxy {
                    rule.via_node = None;
                }
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

impl Default for RoutingRuleSet {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::super::validation::{validate_domain_keyword, validate_rule_match};
    use super::*;

    fn make_rule(country: &str, action: RuleAction) -> RoutingRule {
        RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::GeoIp {
                country_code: country.into(),
            },
            action,
            enabled: true,
            group: None,
            via_node: None,
        }
    }

    #[test]
    fn test_rule_set_ordering() {
        let mut set = RoutingRuleSet::new();
        let r1 = make_rule("RU", RuleAction::Direct);
        let r2 = make_rule("US", RuleAction::Proxy);
        let r3 = make_rule("CN", RuleAction::Block);

        set.add_validated(r1.clone()).unwrap();
        set.add_validated(r2.clone()).unwrap();
        set.add_validated(r3.clone()).unwrap();

        assert_eq!(set.rules().len(), 3);
        assert_eq!(set.rules()[0].match_condition, r1.match_condition);
        assert_eq!(set.rules()[2].match_condition, r3.match_condition);
    }

    #[test]
    fn test_rule_set_move() {
        let mut set = RoutingRuleSet::new();
        let r1 = make_rule("RU", RuleAction::Direct);
        let r2 = make_rule("US", RuleAction::Proxy);
        let r3 = make_rule("CN", RuleAction::Block);

        let r3_match = r3.match_condition.clone();
        set.add_validated(r1).unwrap();
        set.add_validated(r2).unwrap();
        set.add_validated(r3).unwrap();

        set.move_rule(2, 0);
        assert_eq!(set.rules()[0].match_condition, r3_match);
    }

    #[test]
    fn test_rule_set_remove() {
        let mut set = RoutingRuleSet::new();
        let r1 = make_rule("RU", RuleAction::Direct);
        let id = r1.id;
        set.add_validated(r1).unwrap();
        assert_eq!(set.rules().len(), 1);

        let removed = set.remove(&id);
        assert!(removed.is_some());
        assert_eq!(set.rules().len(), 0);
    }

    #[test]
    fn test_enabled_rules_filter() {
        let mut set = RoutingRuleSet::new();
        let mut r1 = make_rule("RU", RuleAction::Direct);
        r1.enabled = false;
        let r2 = make_rule("US", RuleAction::Proxy);

        set.add_validated(r1).unwrap();
        set.add_validated(r2).unwrap();

        let enabled: Vec<_> = set.enabled_rules().collect();
        assert_eq!(enabled.len(), 1);
        assert_eq!(
            enabled[0].match_condition,
            RuleMatch::GeoIp {
                country_code: "US".into()
            }
        );
    }

    #[test]
    fn test_geoip_rule_serialization() {
        let rule = make_rule("RU", RuleAction::Direct);
        let json = serde_json::to_string(&rule).unwrap();
        let deserialized: RoutingRule = serde_json::from_str(&json).unwrap();
        assert_eq!(rule, deserialized);
    }

    #[test]
    fn test_domain_rule() {
        let rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::Domain {
                pattern: "*.google.com".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        };
        let json = serde_json::to_string(&rule).unwrap();
        let deserialized: RoutingRule = serde_json::from_str(&json).unwrap();
        assert_eq!(rule, deserialized);
    }

    #[test]
    fn test_domain_keyword_rule() {
        let rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::DomainKeyword {
                keyword: "sina".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        };
        let json = serde_json::to_string(&rule).unwrap();
        let deserialized: RoutingRule = serde_json::from_str(&json).unwrap();
        assert_eq!(rule, deserialized);
    }

    #[test]
    fn test_domain_full_rule() {
        let rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::DomainFull {
                domain: "example.com".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        };
        let json = serde_json::to_string(&rule).unwrap();
        let deserialized: RoutingRule = serde_json::from_str(&json).unwrap();
        assert_eq!(rule, deserialized);
    }

    #[test]
    fn test_protocol_rule() {
        let rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::Protocol {
                name: "bittorrent".into(),
            },
            action: RuleAction::Block,
            enabled: true,
            group: None,
            via_node: None,
        };
        let json = serde_json::to_string(&rule).unwrap();
        let deserialized: RoutingRule = serde_json::from_str(&json).unwrap();
        assert_eq!(rule, deserialized);
    }

    #[test]
    fn test_port_rule() {
        let rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::Port {
                spec: "1000-2000".into(),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: None,
            via_node: None,
        };
        let json = serde_json::to_string(&rule).unwrap();
        let deserialized: RoutingRule = serde_json::from_str(&json).unwrap();
        assert_eq!(rule, deserialized);
    }

    #[test]
    fn test_network_rule() {
        let rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::Network {
                spec: "tcp,udp".into(),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: None,
            via_node: None,
        };
        let json = serde_json::to_string(&rule).unwrap();
        let deserialized: RoutingRule = serde_json::from_str(&json).unwrap();
        assert_eq!(rule, deserialized);
    }

    #[test]
    fn test_ip_cidr_rule() {
        let rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::IpCidr {
                cidr: "192.168.0.0/16".parse().unwrap(),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: None,
            via_node: None,
        };
        let json = serde_json::to_string(&rule).unwrap();
        let deserialized: RoutingRule = serde_json::from_str(&json).unwrap();
        assert_eq!(rule, deserialized);
    }

    #[test]
    fn test_add_validated_success() {
        let mut set = RoutingRuleSet::new();
        let rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::GeoIp {
                country_code: "US".to_string(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        };

        let result = set.add_validated(rule.clone());
        assert!(result.is_ok());
        assert_eq!(set.rules().len(), 1);
        assert_eq!(set.rules()[0].id, rule.id);
    }

    #[test]
    fn test_add_validated_invalid_country() {
        let mut set = RoutingRuleSet::new();
        let rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::GeoIp {
                country_code: "1RU".to_string(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        };

        let result = set.add_validated(rule);
        assert!(result.is_err());
        assert_eq!(set.rules().len(), 0);
    }

    #[test]
    fn test_add_validated_invalid_domain() {
        let mut set = RoutingRuleSet::new();
        let rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::Domain {
                pattern: ".example.com".to_string(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        };

        let result = set.add_validated(rule);
        assert!(result.is_err());
        assert_eq!(set.rules().len(), 0);
    }

    #[test]
    fn test_add_at_success() {
        let mut set = RoutingRuleSet::new();
        let r1 = make_rule("US", RuleAction::Proxy);
        let r2 = make_rule("CN", RuleAction::Direct);
        set.add_validated(r1.clone()).unwrap();
        set.add_validated(r2.clone()).unwrap();

        let r_middle = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::GeoIp {
                country_code: "RU".to_string(),
            },
            action: RuleAction::Block,
            enabled: true,
            group: None,
            via_node: None,
        };

        let result = set.add_at(1, r_middle.clone());
        assert!(result.is_ok());
        assert_eq!(set.rules().len(), 3);
        assert_eq!(set.rules()[1].id, r_middle.id);
        assert_eq!(set.rules()[0].id, r1.id);
        assert_eq!(set.rules()[2].id, r2.id);
    }

    #[test]
    fn test_add_at_invalid() {
        let mut set = RoutingRuleSet::new();
        let rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::GeoIp {
                country_code: "1Z".to_string(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        };

        let result = set.add_at(0, rule);
        assert!(result.is_err());
        assert_eq!(set.rules().len(), 0);
    }

    #[test]
    fn test_edit_rule_match_condition() {
        let mut set = RoutingRuleSet::new();
        let rule = make_rule("US", RuleAction::Proxy);
        let id = rule.id;
        set.add_validated(rule).unwrap();

        let new_match = RuleMatch::Domain {
            pattern: "example.com".to_string(),
        };

        let result = set.edit_rule(&id, Some(new_match.clone()), None);
        assert!(result.is_ok());
        assert!(result.unwrap());
        assert_eq!(set.rules()[0].match_condition, new_match);
        assert_eq!(set.rules()[0].action, RuleAction::Proxy);
    }

    #[test]
    fn test_edit_rule_action() {
        let mut set = RoutingRuleSet::new();
        let rule = make_rule("US", RuleAction::Proxy);
        let id = rule.id;
        let original_match = rule.match_condition.clone();
        set.add_validated(rule).unwrap();

        let result = set.edit_rule(&id, None, Some(RuleAction::Block));
        assert!(result.is_ok());
        assert!(result.unwrap());
        assert_eq!(set.rules()[0].match_condition, original_match);
        assert_eq!(set.rules()[0].action, RuleAction::Block);
    }

    #[test]
    fn test_edit_rule_both() {
        let mut set = RoutingRuleSet::new();
        let rule = make_rule("US", RuleAction::Proxy);
        let id = rule.id;
        set.add_validated(rule).unwrap();

        let new_match = RuleMatch::GeoSite {
            category: "google".to_string(),
        };

        let result = set.edit_rule(&id, Some(new_match.clone()), Some(RuleAction::Direct));
        assert!(result.is_ok());
        assert!(result.unwrap());
        assert_eq!(set.rules()[0].match_condition, new_match);
        assert_eq!(set.rules()[0].action, RuleAction::Direct);
    }

    #[test]
    fn test_edit_rule_not_found() {
        let mut set = RoutingRuleSet::new();
        let rule = make_rule("US", RuleAction::Proxy);
        set.add_validated(rule).unwrap();

        let random_id = Uuid::new_v4();
        let result = set.edit_rule(&random_id, None, Some(RuleAction::Block));
        assert!(result.is_ok());
        assert!(!result.unwrap());
    }

    #[test]
    fn test_edit_rule_invalid_match() {
        let mut set = RoutingRuleSet::new();
        let rule = make_rule("US", RuleAction::Proxy);
        let id = rule.id;
        set.add_validated(rule).unwrap();

        let invalid_match = RuleMatch::Domain {
            pattern: ".invalid".to_string(),
        };

        let result = set.edit_rule(&id, Some(invalid_match), None);
        assert!(result.is_err());
    }

    #[test]
    fn test_wildcard_domain_keyword_rejected() {
        let wildcard = RuleMatch::DomainKeyword {
            keyword: "*.ru".to_string(),
        };

        assert!(matches!(
            validate_domain_keyword("*.ru"),
            Err(ValidationError::WildcardDomainKeyword(_))
        ));
        assert!(matches!(
            validate_rule_match(&wildcard),
            Err(ValidationError::WildcardDomainKeyword(_))
        ));

        let mut set = RoutingRuleSet::new();
        let mut rule = make_rule("US", RuleAction::Proxy);
        rule.match_condition = wildcard.clone();
        assert!(set.add_validated(rule.clone()).is_err());
        assert!(set.add_at(0, rule.clone()).is_err());
        assert_eq!(set.rules().len(), 0);

        set.add_validated(make_rule("RU", RuleAction::Direct))
            .unwrap();
        let id = set.rules()[0].id;
        assert!(set.edit_rule(&id, Some(wildcard), None).is_err());
        assert_ne!(
            set.rules()[0].match_condition,
            RuleMatch::DomainKeyword {
                keyword: "*.ru".to_string()
            }
        );

        assert!(validate_domain_keyword("sina").is_ok());
        let mut plain = make_rule("DE", RuleAction::Proxy);
        plain.match_condition = RuleMatch::DomainKeyword {
            keyword: "sina".to_string(),
        };
        assert!(set.add_validated(plain).is_ok());
    }

    fn grouped_rule(country: &str, group: Option<&str>) -> RoutingRule {
        let mut rule = make_rule(country, RuleAction::Proxy);
        rule.group = group.map(str::to_string);
        rule
    }

    #[test]
    fn test_runs_keep_interleaved_groups_distinct() {
        let mut set = RoutingRuleSet::new();
        let a1 = grouped_rule("RU", Some("A"));
        let b1 = grouped_rule("US", Some("B"));
        let a2 = grouped_rule("DE", Some("A"));
        let custom = grouped_rule("CN", None);
        set.add_validated(a1.clone()).unwrap();
        set.add_validated(b1.clone()).unwrap();
        set.add_validated(a2.clone()).unwrap();
        set.add_validated(custom.clone()).unwrap();

        assert_eq!(
            set.runs(),
            vec![vec![a1.id], vec![b1.id], vec![a2.id], vec![custom.id]]
        );
        assert_eq!(set.run_of(&a1.id), Some(vec![a1.id]));
        assert_eq!(set.run_of(&Uuid::new_v4()), None);
    }

    #[test]
    fn test_move_run_down_merges_adjacent_groups() {
        let mut set = RoutingRuleSet::new();
        let a1 = grouped_rule("RU", Some("A"));
        let b1 = grouped_rule("US", Some("B"));
        let a2 = grouped_rule("DE", Some("A"));
        set.add_validated(a1.clone()).unwrap();
        set.add_validated(b1.clone()).unwrap();
        set.add_validated(a2.clone()).unwrap();

        assert!(set.move_run(&[a1.id], &[b1.id], false));
        assert_eq!(
            set.rules().iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![b1.id, a1.id, a2.id]
        );
        assert_eq!(set.runs(), vec![vec![b1.id], vec![a1.id, a2.id]]);
        assert_eq!(set.run_of(&a2.id), Some(vec![a1.id, a2.id]));
    }

    #[test]
    fn test_move_run_rejects_stale_self_and_missing_runs() {
        let mut set = RoutingRuleSet::new();
        let a1 = grouped_rule("RU", Some("A"));
        let a2 = grouped_rule("DE", Some("A"));
        let b1 = grouped_rule("US", Some("B"));
        set.add_validated(a1.clone()).unwrap();
        set.add_validated(a2.clone()).unwrap();
        set.add_validated(b1.clone()).unwrap();
        let before = set.rules().to_vec();

        assert!(!set.move_run(&[a1.id], &[b1.id], true));
        assert!(!set.move_run(&[a1.id, a2.id], &[a1.id, a2.id], true));
        assert!(!set.move_run(&[a1.id, a2.id], &[Uuid::new_v4()], true));
        assert_eq!(set.rules(), before.as_slice());

        let stale_run = vec![a1.id];
        assert!(!set.move_run(&stale_run, &[b1.id], true));
        assert_eq!(set.rules(), before.as_slice());
    }

    #[test]
    fn test_move_run_rejects_duplicate_ids() {
        let mut set = RoutingRuleSet::new();
        let x = grouped_rule("RU", Some("A"));
        let y = grouped_rule("DE", Some("A"));
        let b1 = grouped_rule("US", Some("B"));
        let mut duplicate = grouped_rule("FR", Some("A"));
        duplicate.id = x.id;
        set.add_validated(x.clone()).unwrap();
        set.add_validated(y.clone()).unwrap();
        set.add_validated(b1.clone()).unwrap();
        set.rules.push(duplicate);
        let before = set.rules().to_vec();

        assert!(!set.move_run(&[x.id], &[b1.id], true));
        assert_eq!(set.rules(), before.as_slice());
    }

    #[test]
    fn test_move_row_within_run_up_down_and_rejections() {
        let mut set = RoutingRuleSet::new();
        let a1 = grouped_rule("RU", Some("A"));
        let a2 = grouped_rule("DE", Some("A"));
        let a3 = grouped_rule("FR", Some("A"));
        let b1 = grouped_rule("US", Some("B"));
        set.add_validated(a1.clone()).unwrap();
        set.add_validated(a2.clone()).unwrap();
        set.add_validated(a3.clone()).unwrap();
        set.add_validated(b1.clone()).unwrap();
        let run = vec![a1.id, a2.id, a3.id];

        assert!(set.move_row_within_run(&a3.id, &run, &a1.id, true));
        assert_eq!(
            set.rules().iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![a3.id, a1.id, a2.id, b1.id]
        );
        let run = set.run_of(&a1.id).unwrap();
        assert!(set.move_row_within_run(&a3.id, &run, &a2.id, false));
        assert_eq!(
            set.rules().iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![a1.id, a2.id, a3.id, b1.id]
        );

        let run = set.run_of(&a1.id).unwrap();
        assert!(!set.move_row_within_run(&a1.id, &run, &a1.id, true));
        assert!(!set.move_row_within_run(&a2.id, &run, &b1.id, true));
        assert!(!set.move_row_within_run(&b1.id, &run, &a1.id, true));
        assert!(!set.move_row_within_run(&a1.id, &[a1.id], &a2.id, true));
        assert_eq!(
            set.rules().iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![a1.id, a2.id, a3.id, b1.id]
        );
    }

    #[test]
    fn test_move_row_rejects_cross_run_and_same_label_different_run() {
        let mut set = RoutingRuleSet::new();
        let a1 = grouped_rule("RU", Some("A"));
        let b1 = grouped_rule("US", Some("B"));
        let a2 = grouped_rule("DE", Some("A"));
        set.add_validated(a1.clone()).unwrap();
        set.add_validated(b1.clone()).unwrap();
        set.add_validated(a2.clone()).unwrap();
        let before = set.rules().to_vec();

        assert!(!set.move_row_within_run(&a1.id, &[a1.id], &a2.id, true));
        assert!(!set.move_row_within_run(&a1.id, &[a1.id], &b1.id, false));
        assert_eq!(set.rules(), before.as_slice());
    }

    #[test]
    fn test_remove_group_across_runs_preserves_other_metadata() {
        let mut set = RoutingRuleSet::new();
        let mut a1 = grouped_rule("RU", Some("A"));
        a1.enabled = false;
        a1.via_node = Some(ConnectionNodeRef::Manual {
            node_id: Uuid::new_v4(),
        });
        let mut b1 = grouped_rule("US", Some("B"));
        b1.enabled = false;
        b1.via_node = Some(ConnectionNodeRef::Manual {
            node_id: Uuid::new_v4(),
        });
        let a2 = grouped_rule("DE", Some("A"));
        let mut custom = grouped_rule("CN", None);
        custom.action = RuleAction::Direct;
        set.add_validated(a1.clone()).unwrap();
        set.add_validated(b1.clone()).unwrap();
        set.add_validated(a2.clone()).unwrap();
        set.add_validated(custom.clone()).unwrap();

        assert_eq!(set.group_rule_count("A"), 2);
        assert_eq!(set.group_rule_count("B"), 1);
        assert_eq!(set.remove_group("A"), 2);
        assert_eq!(set.remove_group("A"), 0);
        assert_eq!(set.group_rule_count("A"), 0);
        assert_eq!(set.rules(), &[b1.clone(), custom.clone()]);
        assert!(!set.rules()[0].enabled);
        assert_eq!(set.rules()[0].via_node, b1.via_node);
        assert_eq!(set.rules()[0].group, b1.group);
        assert_eq!(set.rules()[1].group, None);
        assert_eq!(set.rules()[1].action, RuleAction::Direct);
    }

    #[test]
    fn add_validated_rejects_duplicate_rule_id() {
        let mut set = RoutingRuleSet::new();
        let rule = make_rule("RU", RuleAction::Direct);
        let id = rule.id;
        set.add_validated(rule).unwrap();

        let mut duplicate = make_rule("US", RuleAction::Proxy);
        duplicate.id = id;
        assert_eq!(
            set.add_validated(duplicate),
            Err(ValidationError::DuplicateRuleId(id))
        );
        assert_eq!(set.rules().len(), 1);
    }

    #[test]
    fn add_at_rejects_duplicate_rule_id() {
        let mut set = RoutingRuleSet::new();
        let rule = make_rule("RU", RuleAction::Direct);
        let id = rule.id;
        set.add_validated(rule).unwrap();

        let mut duplicate = make_rule("US", RuleAction::Proxy);
        duplicate.id = id;
        assert_eq!(
            set.add_at(0, duplicate),
            Err(ValidationError::DuplicateRuleId(id))
        );
        assert_eq!(set.rules().len(), 1);
    }

    #[test]
    fn apply_preset_rejects_invalid_rule_before_any_mutation() {
        use super::super::presets::Preset;

        let preset = Preset::from_rules(
            "Broken",
            "one valid and one invalid rule",
            &[
                make_rule("RU", RuleAction::Direct),
                make_rule("!!", RuleAction::Direct),
            ],
        );
        let mut set = RoutingRuleSet::new();
        let result = set.apply_preset(&preset);
        assert_eq!(
            result,
            Err(ValidationError::InvalidCountryCode("!!".into()))
        );
        assert!(set.rules().is_empty());
    }

    #[test]
    fn edit_rule_clears_via_node_when_action_leaves_proxy() {
        let mut set = RoutingRuleSet::new();
        let mut rule = make_rule("RU", RuleAction::Proxy);
        rule.via_node = Some(super::super::resolve::ConnectionNodeRef::Manual {
            node_id: Uuid::new_v4(),
        });
        let id = rule.id;
        set.add_validated(rule).unwrap();

        set.edit_rule(&id, None, Some(RuleAction::Direct)).unwrap();
        assert_eq!(set.rules()[0].via_node, None);
    }
}
