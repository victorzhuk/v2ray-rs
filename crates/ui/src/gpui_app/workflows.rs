//! Toolkit-independent workflow controllers and parity suite for the GPUI
//! frontend (`port-gpui-workflows`).

use std::collections::HashSet;

use uuid::Uuid;
use v2ray_rs_core::config::{
    ConfigError, ResolvedNodeSet, generator_for, redact_json, validate_runtime_inputs,
};
use v2ray_rs_core::models::{
    AppSettings, BackendType, DnsConfig, DnsProtocol, DnsRule, DnsServerConfig, HostOverride,
    RoutingRule, RoutingRuleSet, Subscription, validate_dns_rule_match, validate_domain_full,
};
use v2ray_rs_core::runtime_snapshot::RuntimeConfigSnapshot;

use crate::workspace::{SettingsBaseline, WorkspaceStore};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedConfigPreview {
    pub raw: String,
    pub redacted: String,
}

/// Builds the generated config preview for either GPUI surface. Runtime inputs
/// are validated before generation, and the masked text never contains a raw
/// error value.
pub fn generate_config_preview(
    nodes: &ResolvedNodeSet<'_>,
    rules: &[RoutingRule],
    settings: &AppSettings,
) -> Result<GeneratedConfigPreview, ConfigError> {
    validate_runtime_inputs(nodes, rules, settings)?;
    let value = generator_for(settings.backend.backend_type).generate(nodes, rules, settings)?;
    let raw = format!("{value:#}");
    let redacted = redact_json(&raw).unwrap_or_else(|| "********".to_string());
    Ok(GeneratedConfigPreview { raw, redacted })
}

pub fn preview_error_messages(err: &ConfigError, label: &str) -> (String, String) {
    (
        format!("{label}: {err}"),
        format!("{label}: {}", err.redacted_message()),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgvParseError {
    Empty,
    UnmatchedSingleQuote,
    UnmatchedDoubleQuote,
    TrailingBackslash,
}

impl std::fmt::Display for ArgvParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("command cannot be empty"),
            Self::UnmatchedSingleQuote => f.write_str("unmatched single quote in command"),
            Self::UnmatchedDoubleQuote => f.write_str("unmatched double quote in command"),
            Self::TrailingBackslash => f.write_str("trailing backslash in command"),
        }
    }
}

/// Shell-free POSIX/GLib-compatible argument splitter matching
/// `glib::shell_parse_argv` semantics: preserves single/double quotes,
/// backslash escapes, empty quoted arguments (`""`), and literal shell
/// metacharacters (`;`, `|`, `&`, `$`, `(`, `)`) without spawning a shell.
pub fn parse_bypass_argv(input: &str) -> Result<Vec<String>, ArgvParseError> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            c if c.is_whitespace() => {
                if in_token {
                    args.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            '\'' => {
                in_token = true;
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == '\'' {
                        closed = true;
                        break;
                    }
                    current.push(next);
                }
                if !closed {
                    return Err(ArgvParseError::UnmatchedSingleQuote);
                }
            }
            '"' => {
                in_token = true;
                let mut closed = false;
                while let Some(next) = chars.next() {
                    match next {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '\\' => {
                            let Some(escaped) = chars.next() else {
                                return Err(ArgvParseError::UnmatchedDoubleQuote);
                            };
                            match escaped {
                                '"' | '\\' | '$' | '`' => current.push(escaped),
                                '\n' => {}
                                other => {
                                    current.push('\\');
                                    current.push(other);
                                }
                            }
                        }
                        other => current.push(other),
                    }
                }
                if !closed {
                    return Err(ArgvParseError::UnmatchedDoubleQuote);
                }
            }
            '\\' => {
                in_token = true;
                let Some(escaped) = chars.next() else {
                    return Err(ArgvParseError::TrailingBackslash);
                };
                if escaped != '\n' {
                    current.push(escaped);
                }
            }
            other => {
                in_token = true;
                current.push(other);
            }
        }
    }

    if in_token {
        args.push(current);
    }
    if args.is_empty() {
        return Err(ArgvParseError::Empty);
    }
    Ok(args)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsDetourChoice {
    Default,
    Direct,
    Proxy,
}

impl DnsDetourChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Direct => "Direct",
            Self::Proxy => "Proxy",
        }
    }

    pub fn as_stored(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Direct => Some("direct"),
            Self::Proxy => Some("proxy"),
        }
    }
}

pub fn dns_detour_choice(stored: Option<&str>, backend: BackendType) -> DnsDetourChoice {
    match stored {
        Some("direct") => DnsDetourChoice::Direct,
        Some("proxy") => DnsDetourChoice::Proxy,
        None if matches!(backend, BackendType::SingBox) => DnsDetourChoice::Direct,
        _ => DnsDetourChoice::Default,
    }
}

pub fn dns_detour_note(backend: BackendType) -> Option<&'static str> {
    match backend {
        BackendType::SingBox => Some(
            "Both detours work: 'proxy' sends DNS through the proxy, 'direct' dials it directly",
        ),
        BackendType::Xray => {
            Some("Only 'direct' has an effect, and only while TUN is enabled; 'proxy' does nothing")
        }
        BackendType::V2ray => None,
    }
}

pub fn dns_strategy_family_note(backend: BackendType) -> Option<&'static str> {
    match backend {
        BackendType::Xray | BackendType::V2ray => Some(
            "Prefer IPv4 and Prefer IPv6 query only the preferred address family on this backend",
        ),
        BackendType::SingBox => None,
    }
}

pub fn parse_dns_port(input: &str) -> Result<Option<u16>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<u16>() {
        Ok(port) if port > 0 => Ok(Some(port)),
        _ => Err("port must be between 1 and 65535".to_string()),
    }
}

pub fn dns_port_display(port: Option<u16>, protocol: DnsProtocol) -> String {
    port.unwrap_or_else(|| protocol.default_port()).to_string()
}

pub fn dns_server_rule_reference_count(dns: &DnsConfig, tag: &str) -> usize {
    dns.rules
        .iter()
        .filter(|rule| rule.server_tag == tag)
        .count()
}

pub fn upsert_dns_server(
    dns: &mut DnsConfig,
    current_revision: u64,
    original_tag: Option<&str>,
    server: DnsServerConfig,
    revision: u64,
) -> Result<(), String> {
    if revision != current_revision {
        return Err("stale revision".to_string());
    }
    let mut candidate = dns.clone();
    match original_tag {
        Some(original) => {
            let Some(idx) = candidate
                .servers
                .iter()
                .position(|existing| existing.tag == original)
            else {
                return Err(format!("DNS server '{original}' no longer exists"));
            };
            if candidate
                .servers
                .iter()
                .enumerate()
                .any(|(i, existing)| i != idx && existing.tag == server.tag)
            {
                return Err(format!("DNS server tag '{}' already exists", server.tag));
            }
            if original != server.tag {
                for rule in &mut candidate.rules {
                    if rule.server_tag == original {
                        rule.server_tag = server.tag.clone();
                    }
                }
            }
            candidate.servers[idx] = server;
        }
        None => {
            if candidate
                .servers
                .iter()
                .any(|existing| existing.tag == server.tag)
            {
                return Err(format!("DNS server tag '{}' already exists", server.tag));
            }
            candidate.servers.push(server);
        }
    }
    candidate.validate().map_err(|err| err.to_string())?;
    *dns = candidate;
    Ok(())
}

pub fn remove_dns_server(dns: &mut DnsConfig, tag: &str) -> usize {
    let server_count = dns.servers.len();
    dns.servers.retain(|server| server.tag != tag);
    if dns.servers.len() == server_count {
        return 0;
    }
    let rule_count = dns.rules.len();
    dns.rules.retain(|rule| rule.server_tag != tag);
    rule_count - dns.rules.len()
}

pub fn upsert_dns_rule(
    dns: &mut DnsConfig,
    current_revision: u64,
    original_index: Option<usize>,
    rule: DnsRule,
    revision: u64,
) -> Result<(), String> {
    if revision != current_revision {
        return Err("stale revision".to_string());
    }
    validate_dns_rule_match(&rule.match_condition).map_err(|err| err.to_string())?;
    if rule.server_tag.is_empty() {
        return Err("DNS rule server tag is required".to_string());
    }
    if !dns.has_server_tag(&rule.server_tag) {
        return Err(format!("DNS server '{}' does not exist", rule.server_tag));
    }
    match original_index {
        Some(index) => {
            if index >= dns.rules.len() {
                return Err("DNS rule index out of bounds".to_string());
            }
            dns.rules[index] = rule;
        }
        None => dns.rules.push(rule),
    }
    Ok(())
}

pub fn remove_dns_rule(dns: &mut DnsConfig, index: usize) -> bool {
    if index >= dns.rules.len() {
        return false;
    }
    dns.rules.remove(index);
    true
}

pub fn upsert_dns_host(
    dns: &mut DnsConfig,
    current_revision: u64,
    original: Option<(&str, &str)>,
    domain: &str,
    ip: &str,
    revision: u64,
) -> Result<(), String> {
    if revision != current_revision {
        return Err("stale revision".to_string());
    }
    let domain = domain.trim();
    let ip = ip.trim();
    if domain.is_empty() || ip.is_empty() {
        return Err("DNS host domain and IP are required".to_string());
    }
    if domain
        .chars()
        .any(|c| c.is_whitespace() || c == '/' || c == ':')
    {
        return Err(format!("invalid host domain: {domain}"));
    }
    validate_domain_full(domain).map_err(|err| err.to_string())?;
    if ip.parse::<std::net::IpAddr>().is_err() {
        return Err(format!("invalid IP address: {ip}"));
    }
    let host = HostOverride {
        domain: domain.to_string(),
        ip: ip.to_string(),
    };
    match original {
        Some((original_domain, original_ip)) => {
            let Some(idx) = dns.hosts.iter().position(|existing| {
                existing.domain == original_domain && existing.ip == original_ip
            }) else {
                return Err(format!(
                    "DNS host '{original_domain}' ({original_ip}) no longer exists"
                ));
            };
            if dns.hosts.iter().enumerate().any(|(i, existing)| {
                i != idx && existing.domain == host.domain && existing.ip == host.ip
            }) {
                return Err(format!(
                    "DNS host '{}' -> '{}' already exists",
                    host.domain, host.ip
                ));
            }
            dns.hosts[idx] = host;
        }
        None => {
            if dns
                .hosts
                .iter()
                .any(|existing| existing.domain == host.domain && existing.ip == host.ip)
            {
                return Err(format!(
                    "DNS host '{}' -> '{}' already exists",
                    host.domain, host.ip
                ));
            }
            dns.hosts.push(host);
        }
    }
    Ok(())
}

pub fn remove_dns_host_exact(dns: &mut DnsConfig, domain: &str, ip: &str) -> bool {
    let Some(index) = dns
        .hosts
        .iter()
        .position(|existing| existing.domain == domain && existing.ip == ip)
    else {
        return false;
    };
    dns.hosts.remove(index);
    true
}

/// Revision-checked reorder controller shared by pointer drag-and-drop and
/// keyboard Move Up / Move Down commands.
#[derive(Debug, Default)]
pub struct SourcesWorkflow {
    pub subscriptions: Vec<Subscription>,
    pub manual_nodes: Vec<v2ray_rs_core::models::ManualNode>,
    pub expanded_subs: HashSet<Uuid>,
    pub collection_revision: u64,
    pub committed_subscriptions: Vec<Subscription>,
    pub pending_move_revision: Option<u64>,
}

impl SourcesWorkflow {
    /// Reorders a subscription by stable UUID and expected collection revision.
    /// Rejects stale revisions or missing targets without mutating.
    pub fn move_subscription(
        &mut self,
        source_id: Uuid,
        target_id: Uuid,
        expected_revision: u64,
    ) -> Result<u64, String> {
        if expected_revision != self.collection_revision {
            return Err("stale drag target: subscriptions changed during move".to_string());
        }
        let from = self
            .subscriptions
            .iter()
            .position(|s| s.id == source_id)
            .ok_or_else(|| "source subscription no longer exists".to_string())?;
        let to = self
            .subscriptions
            .iter()
            .position(|s| s.id == target_id)
            .ok_or_else(|| "target subscription no longer exists".to_string())?;
        if from == to {
            return Ok(self.collection_revision);
        }
        let item = self.subscriptions.remove(from);
        self.subscriptions.insert(to, item);
        self.collection_revision = self.collection_revision.wrapping_add(1);
        self.pending_move_revision = Some(self.collection_revision);
        Ok(self.collection_revision)
    }

    /// Reorders a node strictly within the same subscription. Cross-subscription
    /// drops or stale targets are rejected without mutating either list.
    pub fn move_node(
        &mut self,
        source_sub: Uuid,
        source_node: Uuid,
        target_sub: Uuid,
        target_node: Uuid,
        expected_revision: u64,
    ) -> Result<u64, String> {
        if source_sub != target_sub {
            return Err("cannot move node across different subscriptions".to_string());
        }
        if expected_revision != self.collection_revision {
            return Err("stale drag target: nodes changed during move".to_string());
        }
        let sub = self
            .subscriptions
            .iter_mut()
            .find(|s| s.id == source_sub)
            .ok_or_else(|| "subscription no longer exists".to_string())?;
        let from = sub
            .nodes
            .iter()
            .position(|n| n.id == source_node)
            .ok_or_else(|| "source node no longer exists".to_string())?;
        let to = sub
            .nodes
            .iter()
            .position(|n| n.id == target_node)
            .ok_or_else(|| "target node no longer exists".to_string())?;
        if from == to {
            return Ok(self.collection_revision);
        }
        let item = sub.nodes.remove(from);
        sub.nodes.insert(to, item);
        self.collection_revision = self.collection_revision.wrapping_add(1);
        self.pending_move_revision = Some(self.collection_revision);
        Ok(self.collection_revision)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingSaveOutcome {
    pub rolled_back: bool,
    pub error: Option<String>,
}

/// Routing preferences draft and save-revision controller.
#[derive(Debug, Clone)]
pub struct PreferencesWorkflow {
    pub routing: RoutingRuleSet,
    pub committed_routing: RoutingRuleSet,
    pub routing_revision: u64,
    pub pending_routing_saves: Vec<(u64, RoutingRuleSet)>,
    pub routing_clear_pending: Option<u64>,
}

impl PreferencesWorkflow {
    pub fn open(_settings: AppSettings, routing: RoutingRuleSet, _dialog_id: u64) -> Self {
        let committed_routing = routing.clone();
        Self {
            routing,
            committed_routing,
            routing_revision: 0,
            pending_routing_saves: Vec::new(),
            routing_clear_pending: None,
        }
    }

    pub fn sync_routing_rules(&mut self, routing: RoutingRuleSet) {
        if self.routing != routing {
            self.routing = routing;
            self.routing_changed();
        }
    }

    pub fn move_routing_row(
        &mut self,
        row: Uuid,
        run: &[Uuid],
        target: Uuid,
        before: bool,
        expected_revision: u64,
    ) -> Result<(), String> {
        if expected_revision != self.routing_revision {
            return Err("stale routing list: rules changed during move".to_string());
        }
        if self.routing.move_row_within_run(&row, run, &target, before) {
            self.routing_changed();
            Ok(())
        } else {
            Err("invalid routing rule move".to_string())
        }
    }

    pub fn move_routing_run(
        &mut self,
        source: &[Uuid],
        target: &[Uuid],
        before: bool,
        expected_revision: u64,
    ) -> Result<(), String> {
        if expected_revision != self.routing_revision {
            return Err("stale routing list: rules changed during move".to_string());
        }
        if self.routing.move_run(source, target, before) {
            self.routing_changed();
            Ok(())
        } else {
            Err("invalid routing run move".to_string())
        }
    }

    pub fn remove_routing_group(&mut self, group: &str) -> usize {
        let removed = self.routing.remove_group(group);
        if removed > 0 {
            self.routing_changed();
        }
        removed
    }

    pub fn begin_clear_routing_rules(&mut self) -> Option<u64> {
        if self.routing.rules().is_empty() {
            self.routing_clear_pending = None;
            return None;
        }
        let revision = self.routing_revision;
        self.routing_clear_pending = Some(revision);
        Some(revision)
    }

    pub fn cancel_clear_routing_rules(&mut self) {
        self.routing_clear_pending = None;
    }

    pub fn invalidate_routing_confirmation(&mut self) {
        self.routing_clear_pending = None;
    }

    #[cfg(test)]
    pub fn routing_runs(&self) -> Vec<Vec<Uuid>> {
        self.routing.runs()
    }

    #[cfg(test)]
    pub fn routing_run_of(&self, id: &Uuid) -> Option<Vec<Uuid>> {
        self.routing.run_of(id)
    }

    #[cfg(test)]
    pub fn routing_group_rule_count(&self, group: &str) -> usize {
        self.routing.group_rule_count(group)
    }

    pub fn confirm_clear_routing_rules(&mut self, expected_revision: u64) -> Result<(), String> {
        if self.routing_clear_pending != Some(expected_revision)
            || expected_revision != self.routing_revision
        {
            return Err("clear all confirmation expired".to_string());
        }
        if self.routing.rules().is_empty() {
            self.routing_clear_pending = None;
            return Err("no routing rules to clear".to_string());
        }
        self.routing = RoutingRuleSet::new();
        self.routing_clear_pending = None;
        self.routing_revision = self.routing_revision.wrapping_add(1);
        Ok(())
    }

    pub fn begin_routing_save(&mut self, submitted: RoutingRuleSet) -> (u64, RoutingRuleSet) {
        if self.routing != submitted {
            self.routing = submitted;
            self.routing_changed();
        }
        let revision = self.routing_revision;
        let snapshot = self.routing.clone();
        self.pending_routing_saves
            .push((revision, snapshot.clone()));
        (revision, snapshot)
    }

    pub fn on_routing_saved(
        &mut self,
        revision: u64,
        result: Result<(), String>,
    ) -> RoutingSaveOutcome {
        let Some(index) = self
            .pending_routing_saves
            .iter()
            .position(|(pending, _)| *pending == revision)
        else {
            return RoutingSaveOutcome {
                rolled_back: false,
                error: result.err(),
            };
        };
        let (_, snapshot) = self.pending_routing_saves.remove(index);
        let latest = index == self.pending_routing_saves.len();
        match result {
            Ok(()) => {
                self.committed_routing = snapshot;
                RoutingSaveOutcome {
                    rolled_back: false,
                    error: None,
                }
            }
            Err(err) => {
                if latest {
                    self.routing = self.committed_routing.clone();
                    self.routing_clear_pending = None;
                    self.routing_revision = self.routing_revision.wrapping_add(1);
                    RoutingSaveOutcome {
                        rolled_back: true,
                        error: Some(err),
                    }
                } else {
                    RoutingSaveOutcome {
                        rolled_back: false,
                        error: Some(err),
                    }
                }
            }
        }
    }

    fn routing_changed(&mut self) {
        self.routing_revision = self.routing_revision.wrapping_add(1);
        self.routing_clear_pending = None;
    }
}

pub async fn confirm_discard_runtime_changes(
    store: &WorkspaceStore,
    snapshot: &RuntimeConfigSnapshot,
    expected_baseline: SettingsBaseline,
) -> Result<AppSettings, String> {
    let current = store
        .load_settings()
        .map_err(|e| format!("load settings for discard: {e}"))?;
    let mut restored = current;
    snapshot.restore_settings(&mut restored);

    let saved = store
        .enqueue_preferences(expected_baseline, restored)
        .await
        .map_err(|_| "workspace writer stopped".to_string())?
        .map_err(|e| format!("discard conflicted or failed: {e}"))?;

    let routing_restore = snapshot.routing.clone();
    store
        .enqueue_save_routing_rules(routing_restore)
        .await
        .map_err(|_| "workspace writer stopped".to_string())?
        .map_err(|e| format!("restore routing rules failed: {e}"))?;

    let manual_restore = snapshot.restore_manual_nodes();
    store
        .enqueue_update_manual_nodes(move |nodes| {
            *nodes = manual_restore;
        })
        .await
        .map_err(|_| "workspace writer stopped".to_string())?
        .map_err(|e| format!("restore manual nodes failed: {e}"))?;

    Ok((*saved).clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2ray_rs_core::models::{
        DnsRuleMatch, ManualNode, ProxyNode, RuleAction, RuleMatch, ShadowsocksConfig,
        SubscriptionNode, TrojanConfig, ValidationError, VlessConfig, VmessConfig,
    };
    use v2ray_rs_core::persistence::AppPaths;
    use v2ray_rs_core::profile::AppProfile;

    #[test]
    fn bypass_argv_matches_shell_quoting_without_shell_evaluation() {
        assert_eq!(
            parse_bypass_argv(r#"curl -H "Accept: application/json" https://example.com"#).unwrap(),
            vec![
                "curl",
                "-H",
                "Accept: application/json",
                "https://example.com"
            ]
        );
        assert_eq!(
            parse_bypass_argv(r#"echo "" 'a b' foo\ bar ; rm -rf /"#).unwrap(),
            vec!["echo", "", "a b", "foo bar", ";", "rm", "-rf", "/"]
        );
        assert_eq!(
            parse_bypass_argv(r#"curl "unterminated"#),
            Err(ArgvParseError::UnmatchedDoubleQuote)
        );
        assert_eq!(
            parse_bypass_argv("curl 'unterminated"),
            Err(ArgvParseError::UnmatchedSingleQuote)
        );
        assert_eq!(
            parse_bypass_argv("curl \\"),
            Err(ArgvParseError::TrailingBackslash)
        );
        assert_eq!(parse_bypass_argv("   "), Err(ArgvParseError::Empty));
    }

    #[test]
    fn generated_config_preview_redacts_node_credentials() {
        let node = ProxyNode::Shadowsocks(ShadowsocksConfig {
            address: "192.0.2.1".into(),
            port: 8388,
            method: "aes-256-gcm".into(),
            password: "super-secret-password".into(),
            remark: None,
        });
        let nodes = ResolvedNodeSet::new(&node, &[]);
        let preview = generate_config_preview(&nodes, &[], &AppSettings::default()).unwrap();
        assert!(preview.raw.contains("super-secret-password"));
        assert!(!preview.redacted.contains("super-secret-password"));
        assert!(preview.redacted.contains("********"));
    }

    #[test]
    fn preview_rejects_invalid_inputs_and_keeps_raw_values_out_of_redacted_error() {
        let invalid_node = ProxyNode::Shadowsocks(ShadowsocksConfig {
            address: "192.0.2.1".into(),
            port: 8388,
            method: "aes-256-gcm".into(),
            password: String::new(),
            remark: Some("node-secret-marker".into()),
        });
        let nodes = ResolvedNodeSet::new(&invalid_node, &[]);
        let err = generate_config_preview(&nodes, &[], &AppSettings::default()).unwrap_err();
        assert!(matches!(err, ConfigError::InvalidProxyNode(_)));
        let (_, redacted) = preview_error_messages(&err, "Failed to generate preview");
        assert!(!redacted.contains("node-secret-marker"));
        assert!(redacted.contains("password"), "{redacted}");

        let node = ProxyNode::Shadowsocks(ShadowsocksConfig {
            address: "192.0.2.1".into(),
            port: 8388,
            method: "aes-256-gcm".into(),
            password: "secret-password-marker".into(),
            remark: None,
        });
        let nodes = ResolvedNodeSet::new(&node, &[]);
        let mut settings = AppSettings::default();
        settings.tun.enabled = true;
        settings.tun.exclude_processes = vec!["secret-process-marker/path".into()];
        let err = generate_config_preview(&nodes, &[], &settings).unwrap_err();
        assert!(matches!(
            err,
            ConfigError::InvalidTun(ValidationError::InvalidProcessName(_))
        ));
        let (raw, redacted) = preview_error_messages(&err, "Failed to generate preview");
        assert!(raw.contains("secret-process-marker/path"));
        assert!(!redacted.contains("secret-process-marker"));
        assert!(!redacted.contains("secret-password-marker"));
        assert!(redacted.contains("invalid process name"), "{redacted}");
        assert!(redacted.starts_with("Failed to generate preview: invalid tun config"));
    }

    #[test]
    fn sources_preserve_identity_expansion_and_reject_invalid_drops() {
        let mut wf = SourcesWorkflow::default();
        let mut s1 = Subscription::new_from_file("Dup", "a.txt");
        let mut s2 = Subscription::new_from_file("Dup", "b.txt");
        let n1 = Uuid::from_u128(11);
        let n2 = Uuid::from_u128(12);
        let n3 = Uuid::from_u128(13);
        let make_node = |id: Uuid, remark: &str| SubscriptionNode {
            id,
            node: ProxyNode::Vless(VlessConfig {
                address: "192.0.2.1".into(),
                port: 443,
                uuid: id.to_string(),
                encryption: None,
                flow: None,
                transport: Default::default(),
                tls: None,
                remark: Some(remark.into()),
            }),
            enabled: true,
            last_latency_ms: None,
            last_real_delay_ms: None,
        };
        s1.nodes = vec![make_node(n1, "N"), make_node(n2, "N")];
        s2.nodes = vec![make_node(n3, "N")];
        let s1_id = s1.id;
        let s2_id = s2.id;
        wf.subscriptions = vec![s1.clone(), s2.clone()];
        wf.committed_subscriptions = vec![s1, s2];
        wf.expanded_subs.insert(s1_id);
        wf.collection_revision = 1;

        let rev = wf.collection_revision;
        assert!(wf.move_node(s1_id, n1, s2_id, n3, rev).is_err());
        assert_eq!(wf.subscriptions[0].nodes.len(), 2);
        assert_eq!(wf.subscriptions[1].nodes.len(), 1);

        let _moved_rev = wf.move_subscription(s1_id, s2_id, rev).unwrap();
        assert_eq!(wf.subscriptions[1].id, s1_id);
        assert!(wf.expanded_subs.contains(&s1_id));
        assert!(!wf.expanded_subs.contains(&s2_id));
        assert!(wf.move_subscription(s2_id, s1_id, rev).is_err());
    }

    #[test]
    fn dns_detour_choice_defaults_and_stored_tags() {
        assert_eq!(
            dns_detour_choice(None, BackendType::SingBox),
            DnsDetourChoice::Direct
        );
        assert_eq!(
            dns_detour_choice(None, BackendType::Xray),
            DnsDetourChoice::Default
        );
        assert_eq!(
            dns_detour_choice(Some("proxy"), BackendType::Xray),
            DnsDetourChoice::Proxy
        );
        assert_eq!(
            dns_detour_choice(Some("unknown"), BackendType::SingBox),
            DnsDetourChoice::Default
        );
    }

    #[test]
    fn parse_dns_port_accepts_optional_valid_port() {
        assert_eq!(parse_dns_port("  "), Ok(None));
        assert_eq!(parse_dns_port("853"), Ok(Some(853)));
        assert!(parse_dns_port("0").is_err());
        assert!(parse_dns_port("70000").is_err());
        assert!(parse_dns_port("abc").is_err());
    }

    #[test]
    fn dns_port_display_uses_protocol_default_when_unset() {
        assert_eq!(dns_port_display(None, DnsProtocol::Doh), "443");
        assert_eq!(dns_port_display(None, DnsProtocol::Udp), "53");
        assert_eq!(dns_port_display(Some(5353), DnsProtocol::Doh), "5353");
    }

    #[test]
    fn dns_mutation_helpers_preserve_references_and_reject_invalid_edits() {
        fn server(tag: &str, address: &str) -> DnsServerConfig {
            DnsServerConfig {
                tag: tag.to_string(),
                protocol: DnsProtocol::Udp,
                address: address.to_string(),
                port: None,
                detour: None,
            }
        }
        fn rule(suffix: &str, server_tag: &str) -> DnsRule {
            DnsRule {
                match_condition: DnsRuleMatch::DomainSuffix {
                    suffix: suffix.to_string(),
                },
                server_tag: server_tag.to_string(),
            }
        }

        let mut dns = AppSettings::default().dns;
        assert_eq!(dns_server_rule_reference_count(&dns, "remote"), 0);

        let rev = 0;
        upsert_dns_rule(&mut dns, rev, None, rule("example.com", "remote"), rev).unwrap();
        upsert_dns_rule(&mut dns, rev, None, rule("example.org", "remote"), rev).unwrap();
        assert_eq!(dns_server_rule_reference_count(&dns, "remote"), 2);

        // Renaming a server updates every rule reference exactly once.
        upsert_dns_server(
            &mut dns,
            rev,
            Some("remote"),
            server("renamed", "1.1.1.1"),
            rev,
        )
        .unwrap();
        assert!(!dns.has_server_tag("remote"));
        assert!(dns.has_server_tag("renamed"));
        assert_eq!(dns_server_rule_reference_count(&dns, "renamed"), 2);
        assert_eq!(dns_server_rule_reference_count(&dns, "remote"), 0);
        assert!(dns.rules.iter().all(|r| r.server_tag == "renamed"));

        // Duplicate tag is rejected without touching servers or rules.
        let snapshot = dns.clone();
        assert!(
            upsert_dns_server(
                &mut dns,
                rev,
                Some("renamed"),
                server("domestic", "1.1.1.1"),
                rev,
            )
            .is_err()
        );
        assert!(
            upsert_dns_server(&mut dns, rev, None, server("domestic", "8.8.8.8"), rev).is_err()
        );
        assert_eq!(dns, snapshot);

        // Removing a referenced server also removes its dependent rules.
        assert_eq!(remove_dns_server(&mut dns, "renamed"), 2);
        assert!(!dns.has_server_tag("renamed"));
        assert!(dns.rules.is_empty());
        assert_eq!(remove_dns_server(&mut dns, "missing"), 0);

        // Stale revisions are rejected for server, rule and host upserts.
        let snapshot = dns.clone();
        assert!(
            upsert_dns_server(&mut dns, rev, None, server("fresh", "9.9.9.9"), rev + 1).is_err()
        );
        assert!(
            upsert_dns_rule(
                &mut dns,
                rev,
                None,
                rule("stale.example", "domestic"),
                rev + 1,
            )
            .is_err()
        );
        assert!(upsert_dns_host(&mut dns, rev, None, "stale.example", "1.2.3.4", rev + 1).is_err());
        assert_eq!(dns, snapshot);

        // Rule with an unknown server tag or invalid matcher is rejected.
        assert!(
            upsert_dns_rule(&mut dns, rev, None, rule("example.net", "missing"), rev,).is_err()
        );
        assert!(upsert_dns_rule(&mut dns, rev, None, rule("", "domestic"), rev).is_err());
        assert_eq!(dns, snapshot);

        // Exact pair host editing preserves a sibling entry with the same domain.
        upsert_dns_host(&mut dns, rev, None, "a.example", "1.1.1.1", rev).unwrap();
        upsert_dns_host(&mut dns, rev, None, "a.example", "2.2.2.2", rev).unwrap();
        upsert_dns_host(
            &mut dns,
            rev,
            Some(("a.example", "1.1.1.1")),
            "a.example",
            "3.3.3.3",
            rev,
        )
        .unwrap();
        assert_eq!(dns.hosts.len(), 2);
        assert!(
            dns.hosts
                .iter()
                .any(|h| h.domain == "a.example" && h.ip == "3.3.3.3")
        );
        assert!(
            dns.hosts
                .iter()
                .any(|h| h.domain == "a.example" && h.ip == "2.2.2.2")
        );

        // Duplicate pair and invalid host fields are rejected.
        let snapshot = dns.clone();
        assert!(upsert_dns_host(&mut dns, rev, None, "a.example", "2.2.2.2", rev).is_err());
        assert!(
            upsert_dns_host(
                &mut dns,
                rev,
                Some(("a.example", "3.3.3.3")),
                "a.example",
                "2.2.2.2",
                rev,
            )
            .is_err()
        );
        assert!(upsert_dns_host(&mut dns, rev, None, "", "1.2.3.4", rev).is_err());
        assert!(upsert_dns_host(&mut dns, rev, None, "b.example", "not-an-ip", rev).is_err());
        for bad_domain in [
            "bad domain",
            "https://bad.example",
            "bad:example",
            "*.bad.example",
        ] {
            assert!(
                upsert_dns_host(&mut dns, rev, None, bad_domain, "1.2.3.4", rev).is_err(),
                "domain should be rejected: {bad_domain}"
            );
        }
        assert_eq!(dns, snapshot);

        // Rule removal reports bounds and removes the rule on success.
        upsert_dns_rule(&mut dns, rev, None, rule("remove.example", "domestic"), rev).unwrap();
        let snapshot = dns.clone();
        assert!(!remove_dns_rule(&mut dns, 5));
        assert_eq!(dns, snapshot);
        assert!(remove_dns_rule(&mut dns, 0));
        assert!(dns.rules.is_empty());
    }

    #[tokio::test]
    async fn discard_restores_only_runtime_changes_and_roundtrips_all_protocols_across_frontends() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        paths.ensure_dirs().unwrap();
        let store = WorkspaceStore::new(paths.clone());

        let original_settings = store.load_settings().unwrap();
        let mut routing = RoutingRuleSet::new();
        routing
            .add_validated(RoutingRule {
                id: Uuid::from_u128(101),
                enabled: true,
                match_condition: RuleMatch::Domain {
                    pattern: "example.org".into(),
                },
                action: RuleAction::Direct,
                group: None,
                via_node: None,
            })
            .unwrap();
        let manual_nodes = vec![
            ManualNode::new(ProxyNode::Vless(VlessConfig {
                address: "192.0.2.1".into(),
                port: 443,
                uuid: Uuid::from_u128(201).to_string(),
                encryption: None,
                flow: Some("xtls-rprx-vision".into()),
                transport: Default::default(),
                tls: None,
                remark: Some("vless-1".into()),
            })),
            ManualNode::new(ProxyNode::Vmess(VmessConfig {
                address: "192.0.2.2".into(),
                port: 443,
                uuid: Uuid::from_u128(202).to_string(),
                alter_id: 0,
                security: "auto".into(),
                transport: Default::default(),
                tls: None,
                remark: Some("vmess-1".into()),
            })),
            ManualNode::new(ProxyNode::Shadowsocks(ShadowsocksConfig {
                address: "192.0.2.3".into(),
                port: 8388,
                method: "2022-blake3-aes-128-gcm".into(),
                password: "secret".into(),
                remark: Some("ss-1".into()),
            })),
            ManualNode::new(ProxyNode::Trojan(TrojanConfig {
                address: "192.0.2.4".into(),
                port: 443,
                password: "secret".into(),
                transport: Default::default(),
                tls: None,
                remark: Some("trojan-1".into()),
            })),
        ];

        store
            .enqueue_save_routing_rules(routing.clone())
            .await
            .unwrap()
            .unwrap();
        store
            .enqueue_save_manual_nodes(manual_nodes.clone())
            .await
            .unwrap()
            .unwrap();

        let snapshot = RuntimeConfigSnapshot {
            backend_type: original_settings.backend.backend_type,
            binary_path: original_settings.backend.binary_path.clone(),
            config_output_dir: original_settings.backend.config_output_dir.clone(),
            socks_port: original_settings.socks_port,
            http_port: original_settings.http_port,
            listen_address: original_settings.listen_address.clone(),
            dns: original_settings.dns.clone(),
            routing: routing.clone(),
            manual_nodes: manual_nodes.clone(),
            subscriptions: Vec::new(),
            auto_resolve_strategy: original_settings.auto_resolve_strategy,
            use_real_delay_for_lowest_latency: original_settings.real_delay.use_for_lowest_latency,
            tun: original_settings.tun.clone(),
            antidpi: original_settings.antidpi.clone(),
            idle_timeout_secs: original_settings.idle_timeout_secs,
            ws_heartbeat_secs: original_settings.ws_heartbeat_secs,
            tcp_keepalive_secs: original_settings.tcp_keepalive_secs,
            logging: original_settings.logging,
            timestamp: 0,
        };

        // User edits both a runtime field (socks_port) AND an unrelated preference (notifications_enabled).
        let mut edited = original_settings.clone();
        edited.socks_port = 11808;
        edited.notifications_enabled = !original_settings.notifications_enabled;
        let saved_edited = store
            .enqueue_preferences(SettingsBaseline::new(&original_settings), edited.clone())
            .await
            .unwrap()
            .unwrap();

        // Stale baseline discard must be refused.
        assert!(
            confirm_discard_runtime_changes(
                &store,
                &snapshot,
                SettingsBaseline::new(&original_settings)
            )
            .await
            .is_err()
        );

        // Confirmed discard with current baseline restores socks_port while preserving notifications_enabled.
        let after = confirm_discard_runtime_changes(
            &store,
            &snapshot,
            SettingsBaseline::new(&saved_edited),
        )
        .await
        .unwrap();
        assert_eq!(after.socks_port, original_settings.socks_port);
        assert_eq!(after.notifications_enabled, edited.notifications_enabled);

        // Reopen store sequentially (GTK -> GPUI -> GTK fixture parity check).
        let reopened = WorkspaceStore::new(paths);
        assert_eq!(reopened.load_settings().unwrap(), after);
        assert_eq!(reopened.load_manual_nodes().unwrap(), manual_nodes);
        assert_eq!(reopened.load_routing_rules().unwrap(), routing);
    }

    #[test]
    fn remove_dns_host_exact_removes_only_matching_pair() {
        let mut dns = AppSettings::default().dns;
        let rev = 0;
        upsert_dns_host(&mut dns, rev, None, "a.example", "1.1.1.1", rev).unwrap();
        upsert_dns_host(&mut dns, rev, None, "a.example", "2.2.2.2", rev).unwrap();

        let before_absent = dns.clone();
        assert!(!remove_dns_host_exact(&mut dns, "a.example", "3.3.3.3"));
        assert_eq!(dns, before_absent);

        assert!(remove_dns_host_exact(&mut dns, "a.example", "1.1.1.1"));
        assert_eq!(dns.hosts.len(), 1);
        assert_eq!(dns.hosts[0].domain, "a.example");
        assert_eq!(dns.hosts[0].ip, "2.2.2.2");

        assert!(!remove_dns_host_exact(
            &mut dns,
            "missing.example",
            "2.2.2.2"
        ));
        assert_eq!(dns.hosts.len(), 1);
        assert_eq!(dns.hosts[0].ip, "2.2.2.2");
    }

    fn routing_rule(id: u128, group: Option<&str>) -> RoutingRule {
        RoutingRule {
            id: Uuid::from_u128(id),
            match_condition: RuleMatch::Domain {
                pattern: format!("rule-{id}.example"),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: group.map(str::to_string),
            via_node: None,
        }
    }

    fn routing_pref(rules: Vec<RoutingRule>) -> PreferencesWorkflow {
        let mut set = RoutingRuleSet::new();
        for rule in rules {
            set.add_validated(rule).unwrap();
        }
        PreferencesWorkflow::open(AppSettings::default(), set, 1)
    }

    #[test]
    fn preferences_remove_routing_group_across_runs_preserves_other_rules() {
        let mut pref = routing_pref(vec![
            routing_rule(1, Some("A")),
            routing_rule(2, Some("B")),
            routing_rule(3, Some("A")),
            routing_rule(4, None),
        ]);
        assert_eq!(pref.routing_group_rule_count("A"), 2);
        let revision = pref.routing_revision;
        assert_eq!(pref.remove_routing_group("A"), 2);
        assert_eq!(pref.remove_routing_group("A"), 0);
        assert_eq!(
            pref.routing
                .rules()
                .iter()
                .map(|r| r.id)
                .collect::<Vec<_>>(),
            vec![Uuid::from_u128(2), Uuid::from_u128(4)]
        );
        assert_eq!(pref.routing_revision, revision.wrapping_add(1));
    }

    #[test]
    fn preferences_move_routing_run_and_reject_stale_or_self_moves() {
        let mut pref = routing_pref(vec![
            routing_rule(1, Some("A")),
            routing_rule(2, Some("A")),
            routing_rule(3, Some("B")),
            routing_rule(4, Some("A")),
        ]);
        let runs = pref.routing_runs();
        assert_eq!(
            runs,
            vec![
                vec![Uuid::from_u128(1), Uuid::from_u128(2)],
                vec![Uuid::from_u128(3)],
                vec![Uuid::from_u128(4)],
            ]
        );
        let revision = pref.routing_revision;
        let source = runs[0].clone();
        let target = runs[1].clone();
        let before = pref.routing.rules().to_vec();
        assert!(
            pref.move_routing_run(&source, &target, false, revision.wrapping_sub(1))
                .is_err()
        );
        assert_eq!(pref.routing.rules(), before.as_slice());
        assert_eq!(pref.routing_revision, revision);

        assert!(
            pref.move_routing_run(&source, &source, false, revision)
                .is_err()
        );
        assert_eq!(pref.routing_revision, revision);

        pref.move_routing_run(&source, &target, false, revision)
            .unwrap();
        assert_eq!(
            pref.routing
                .rules()
                .iter()
                .map(|r| r.id)
                .collect::<Vec<_>>(),
            vec![
                Uuid::from_u128(3),
                Uuid::from_u128(1),
                Uuid::from_u128(2),
                Uuid::from_u128(4),
            ]
        );
        assert_eq!(
            pref.routing_runs(),
            vec![
                vec![Uuid::from_u128(3)],
                vec![Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(4)],
            ]
        );
        assert_eq!(pref.routing_revision, revision.wrapping_add(1));
    }

    #[test]
    fn preferences_move_routing_row_within_run_only() {
        let mut pref = routing_pref(vec![
            routing_rule(1, Some("A")),
            routing_rule(2, Some("A")),
            routing_rule(3, Some("B")),
        ]);
        let revision = pref.routing_revision;
        let run = pref.routing_run_of(&Uuid::from_u128(1)).unwrap();
        let before = pref.routing.rules().to_vec();

        // Cross-run and stale revisions must not mutate or advance.
        assert!(
            pref.move_routing_row(
                Uuid::from_u128(1),
                &run,
                Uuid::from_u128(3),
                false,
                revision,
            )
            .is_err()
        );
        assert_eq!(pref.routing.rules(), before.as_slice());
        assert_eq!(pref.routing_revision, revision);

        assert!(
            pref.move_routing_row(
                Uuid::from_u128(1),
                &run,
                Uuid::from_u128(2),
                false,
                revision.wrapping_add(1),
            )
            .is_err()
        );
        assert_eq!(pref.routing_revision, revision);

        pref.move_routing_row(Uuid::from_u128(2), &run, Uuid::from_u128(1), true, revision)
            .unwrap();
        assert_eq!(
            pref.routing
                .rules()
                .iter()
                .map(|r| r.id)
                .collect::<Vec<_>>(),
            vec![Uuid::from_u128(2), Uuid::from_u128(1), Uuid::from_u128(3),]
        );
        assert_eq!(pref.routing_revision, revision.wrapping_add(1));
    }

    #[test]
    fn preferences_clear_confirmation_binds_to_revision_and_invalidates() {
        let mut pref = routing_pref(vec![routing_rule(1, Some("A")), routing_rule(2, None)]);
        assert!(pref.begin_clear_routing_rules().is_some());
        let revision = pref.routing_revision;
        assert_eq!(pref.routing_clear_pending, Some(revision));

        // Stale or wrong revision confirmation rejected without mutation.
        assert!(
            pref.confirm_clear_routing_rules(revision.wrapping_add(1))
                .is_err()
        );
        assert_eq!(pref.routing.rules().len(), 2);
        assert_eq!(pref.routing_clear_pending, Some(revision));

        // Cancel clears the pending confirmation only.
        pref.cancel_clear_routing_rules();
        assert!(pref.confirm_clear_routing_rules(revision).is_err());
        assert_eq!(pref.routing.rules().len(), 2);

        // Edit invalidates pending confirmation via revision change.
        assert!(pref.begin_clear_routing_rules().is_some());
        pref.remove_routing_group("A");
        assert!(pref.routing_clear_pending.is_none());
        assert!(pref.confirm_clear_routing_rules(revision).is_err());
        assert_eq!(pref.routing.rules().len(), 1);

        // Explicit invalidation (tab switch or close) drops confirmation.
        let revision = pref.routing_revision;
        assert!(pref.begin_clear_routing_rules().is_some());
        pref.invalidate_routing_confirmation();
        assert!(pref.confirm_clear_routing_rules(revision).is_err());
        assert_eq!(pref.routing.rules().len(), 1);

        // Confirm clears and persists an empty list.
        assert!(pref.begin_clear_routing_rules().is_some());
        pref.confirm_clear_routing_rules(revision).unwrap();
        assert!(pref.routing.rules().is_empty());
        assert!(pref.routing_clear_pending.is_none());
        assert_eq!(pref.routing_revision, revision.wrapping_add(1));
        assert!(pref.begin_clear_routing_rules().is_none());
    }

    fn routing_ids(set: &RoutingRuleSet) -> Vec<Uuid> {
        set.rules().iter().map(|rule| rule.id).collect()
    }

    fn moved_routing_pref() -> PreferencesWorkflow {
        routing_pref(vec![
            routing_rule(1, None),
            routing_rule(2, None),
            routing_rule(3, None),
            routing_rule(4, None),
        ])
    }

    #[test]
    fn preferences_routing_older_save_failure_preserves_newer_pending_move() {
        let mut pref = moved_routing_pref();
        let initial = routing_ids(&pref.routing);
        let run = pref.routing_run_of(&Uuid::from_u128(1)).unwrap();
        let revision = pref.routing_revision;
        pref.move_routing_row(Uuid::from_u128(4), &run, Uuid::from_u128(1), true, revision)
            .unwrap();
        let first_snapshot = pref.routing.clone();
        let (first_revision, _) = pref.begin_routing_save(first_snapshot);
        assert_eq!(
            routing_ids(&pref.routing),
            vec![
                Uuid::from_u128(4),
                Uuid::from_u128(1),
                Uuid::from_u128(2),
                Uuid::from_u128(3),
            ]
        );

        let run = pref.routing_run_of(&Uuid::from_u128(1)).unwrap();
        let revision = pref.routing_revision;
        pref.move_routing_row(Uuid::from_u128(3), &run, Uuid::from_u128(1), true, revision)
            .unwrap();
        let second_snapshot = pref.routing.clone();
        let (second_revision, _) = pref.begin_routing_save(second_snapshot);
        assert_ne!(first_revision, second_revision);
        let newer = routing_ids(&pref.routing);
        assert_eq!(
            newer,
            vec![
                Uuid::from_u128(4),
                Uuid::from_u128(3),
                Uuid::from_u128(1),
                Uuid::from_u128(2),
            ]
        );

        let outcome = pref.on_routing_saved(first_revision, Err("disk full".into()));
        assert!(!outcome.rolled_back);
        assert_eq!(outcome.error.as_deref(), Some("disk full"));
        assert_eq!(routing_ids(&pref.routing), newer);
        assert_eq!(routing_ids(&pref.committed_routing), initial);
        assert_eq!(pref.pending_routing_saves.len(), 1);

        let outcome = pref.on_routing_saved(second_revision, Ok(()));
        assert!(!outcome.rolled_back);
        assert!(outcome.error.is_none());
        assert_eq!(routing_ids(&pref.committed_routing), newer);
        assert!(pref.pending_routing_saves.is_empty());
    }

    #[test]
    fn preferences_routing_latest_save_failure_restores_committed_order() {
        let mut pref = moved_routing_pref();
        let initial = routing_ids(&pref.routing);
        let run = pref.routing_run_of(&Uuid::from_u128(1)).unwrap();
        let revision = pref.routing_revision;
        pref.move_routing_row(Uuid::from_u128(4), &run, Uuid::from_u128(1), true, revision)
            .unwrap();
        let snapshot = pref.routing.clone();
        let (save_revision, _) = pref.begin_routing_save(snapshot);

        let outcome = pref.on_routing_saved(save_revision, Err("workspace writer stopped".into()));
        assert!(outcome.rolled_back);
        assert_eq!(outcome.error.as_deref(), Some("workspace writer stopped"));
        assert_eq!(routing_ids(&pref.routing), initial);
        assert_eq!(pref.committed_routing, pref.routing);
        assert!(pref.pending_routing_saves.is_empty());
        assert_ne!(pref.routing_revision, save_revision);
    }

    #[test]
    fn preferences_routing_success_advances_committed_order() {
        let mut pref = moved_routing_pref();
        let initial = routing_ids(&pref.routing);
        let run = pref.routing_run_of(&Uuid::from_u128(1)).unwrap();
        let revision = pref.routing_revision;
        pref.move_routing_row(Uuid::from_u128(4), &run, Uuid::from_u128(1), true, revision)
            .unwrap();
        let snapshot = pref.routing.clone();
        let (save_revision, _) = pref.begin_routing_save(snapshot);
        let moved = routing_ids(&pref.routing);
        assert_ne!(moved, initial);

        let outcome = pref.on_routing_saved(save_revision, Ok(()));
        assert!(!outcome.rolled_back);
        assert!(outcome.error.is_none());
        assert_eq!(routing_ids(&pref.committed_routing), moved);
        assert_eq!(routing_ids(&pref.routing), moved);
        assert!(pref.pending_routing_saves.is_empty());
    }
}
