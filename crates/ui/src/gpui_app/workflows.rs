#![allow(dead_code)]
//! Toolkit-independent workflow controllers and parity suite for the GPUI
//! frontend (`port-gpui-workflows`):
//! - POSIX/GLib-compatible shell-free argv parsing for `Run with bypass`
//! - Token-scoped Config Preview with redaction and stale-read rejection
//! - Stable-identity virtualized source projection and revision-checked drag/keyboard reorder
//! - Onboarding wizard preserving preloaded settings and stripping `v2raytun://import/`
//! - All 6 Preferences pages (System, Network, Routing, DNS, TUN, Anti-DPI)
//!   with programmatic-update re-entrancy guards and revision-checked rollback
//! - Confirmed, revision-checked `Discard` restoring only runtime-relevant settings

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use uuid::Uuid;
use v2ray_rs_core::backend::{DetectedBackend, all_install_guidance, detect_all};
use v2ray_rs_core::config::effective_dns::{EffectiveDns, effective_dns};
use v2ray_rs_core::config::{
    ConfigError, ResolvedNodeSet, generator_for, redact_json, validate_runtime_inputs,
};
use v2ray_rs_core::models::{
    AppSettings, BackendType, DnsConfig, DnsProtocol, DnsProviderPreset, DnsRule, DnsServerConfig,
    HostOverride, Language, ManualNode, ProxyNode, RoutingRule, RoutingRuleSet, Subscription,
    builtin_presets, validate_dns_rule_match, validate_domain_full,
};
use v2ray_rs_core::runtime_snapshot::RuntimeConfigSnapshot;
use v2ray_rs_subscription::reconcile_nodes;

use crate::workspace::{SettingsBaseline, WorkspaceStore};

pub const INVALID_PREVIEW_NOTICE: &str = "The generated config is not valid JSON and cannot be previewed safely.\nEnable “Reveal raw” to see the original file content.";
pub const PREVIEW_ERROR_NOTICE: &str = "The prepared config could not be generated or loaded.\nEnable “Reveal raw” to see the error details.";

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

/// Strips the `v2raytun://import/` deep-link prefix shared by onboarding and
/// subscription import dialogs.
pub fn strip_v2raytun_import_prefix(input: &str) -> String {
    let trimmed = input.trim();
    for prefix in ["v2raytun://import/", "V2RAYTUN://IMPORT/"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    trimmed.to_string()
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

/// Token-scoped controller for `config-preview` that guarantees:
/// - Opening, reopening, or switching path immediately clears prior plaintext
///   and starts masked (`reveal_raw = false`).
/// - Same-file `refresh()` preserves the user's current reveal choice, while
///   still honoring `set_reveal(false)` toggled before an async read finishes.
/// - Late reads from closed views or switched paths are discarded.
/// - `copy_path()` only exposes the active file's absolute path, never secrets.
#[derive(Debug, Clone)]
pub struct ConfigPreviewController {
    open_session: u64,
    active_token: u64,
    is_open: bool,
    path: PathBuf,
    raw_content: Option<String>,
    redacted_content: Option<String>,
    reveal_raw: bool,
    status_error: Option<String>,
}

impl Default for ConfigPreviewController {
    fn default() -> Self {
        Self {
            open_session: 0,
            active_token: 0,
            is_open: false,
            path: PathBuf::new(),
            raw_content: None,
            redacted_content: None,
            reveal_raw: false,
            status_error: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewReadToken {
    pub session: u64,
    pub request: u64,
}

impl ConfigPreviewController {
    pub fn open(&mut self, path: PathBuf) -> PreviewReadToken {
        self.open_session = self.open_session.wrapping_add(1);
        self.is_open = true;
        self.switch_path_internal(path)
    }

    pub fn set_path(&mut self, path: PathBuf) -> PreviewReadToken {
        self.switch_path_internal(path)
    }

    fn switch_path_internal(&mut self, path: PathBuf) -> PreviewReadToken {
        self.active_token = self.active_token.wrapping_add(1);
        self.path = path;
        self.raw_content = None;
        self.redacted_content = None;
        self.reveal_raw = false;
        self.status_error = None;
        PreviewReadToken {
            session: self.open_session,
            request: self.active_token,
        }
    }

    pub fn refresh(&mut self) -> Option<PreviewReadToken> {
        if !self.is_open {
            return None;
        }
        self.active_token = self.active_token.wrapping_add(1);
        Some(PreviewReadToken {
            session: self.open_session,
            request: self.active_token,
        })
    }

    pub fn set_reveal(&mut self, reveal: bool) {
        self.reveal_raw = reveal;
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.open_session = self.open_session.wrapping_add(1);
        self.raw_content = None;
        self.redacted_content = None;
        self.reveal_raw = false;
        self.status_error = None;
    }

    pub fn complete_read(
        &mut self,
        token: PreviewReadToken,
        result: Result<String, String>,
    ) -> bool {
        if !self.is_open || token.session != self.open_session || token.request != self.active_token
        {
            return false;
        }
        match result {
            Ok(raw) => {
                self.redacted_content = redact_json(&raw);
                self.raw_content = Some(raw);
                self.status_error = None;
            }
            Err(err) => {
                self.raw_content = None;
                self.redacted_content = None;
                self.status_error = Some(err);
            }
        }
        true
    }

    /// Returns the text displayed AND exposed to assistive technology: never
    /// exposes raw secrets when `reveal_raw` is false.
    pub fn visible_and_accessible_text(&self) -> String {
        if let Some(err) = &self.status_error {
            return if self.reveal_raw {
                err.clone()
            } else {
                PREVIEW_ERROR_NOTICE.to_string()
            };
        }
        if self.reveal_raw {
            return self.raw_content.clone().unwrap_or_default();
        }
        match (&self.raw_content, &self.redacted_content) {
            (Some(_), Some(redacted)) => redacted.clone(),
            (Some(_), None) => INVALID_PREVIEW_NOTICE.to_string(),
            (None, _) => String::new(),
        }
    }

    pub fn copy_path(&self) -> String {
        std::fs::canonicalize(&self.path)
            .unwrap_or_else(|_| self.path.clone())
            .display()
            .to_string()
    }

    pub fn is_revealed(&self) -> bool {
        self.reveal_raw
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Stable-identity row key for virtualized subscription lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VisibleSourceRow {
    Subscription(Uuid),
    Node {
        subscription_id: Uuid,
        node_id: Uuid,
    },
}

/// Revision-checked reorder controller shared by pointer drag-and-drop and
/// keyboard Move Up / Move Down commands.
#[derive(Debug, Default)]
pub struct SourcesWorkflow {
    pub subscriptions: Vec<Subscription>,
    pub manual_nodes: Vec<ManualNode>,
    pub expanded_subs: HashSet<Uuid>,
    pub focused_row: Option<VisibleSourceRow>,
    pub collection_revision: u64,
    pub committed_subscriptions: Vec<Subscription>,
    pub pending_move_revision: Option<u64>,
    pub last_error: Option<String>,
}

impl SourcesWorkflow {
    pub fn load(&mut self, subscriptions: Vec<Subscription>, manual_nodes: Vec<ManualNode>) {
        self.subscriptions = subscriptions.clone();
        self.committed_subscriptions = subscriptions;
        self.manual_nodes = manual_nodes;
        let existing_ids: HashSet<Uuid> = self.subscriptions.iter().map(|s| s.id).collect();
        self.expanded_subs.retain(|id| existing_ids.contains(id));
        self.collection_revision = self.collection_revision.wrapping_add(1);
    }

    pub fn visible_rows(&self) -> Vec<VisibleSourceRow> {
        let mut rows = Vec::new();
        for sub in &self.subscriptions {
            rows.push(VisibleSourceRow::Subscription(sub.id));
            if self.expanded_subs.contains(&sub.id) {
                for node in &sub.nodes {
                    rows.push(VisibleSourceRow::Node {
                        subscription_id: sub.id,
                        node_id: node.id,
                    });
                }
            }
        }
        rows
    }

    pub fn toggle_expanded(&mut self, sub_id: Uuid) -> bool {
        if !self.subscriptions.iter().any(|s| s.id == sub_id) {
            return false;
        }
        if !self.expanded_subs.remove(&sub_id) {
            self.expanded_subs.insert(sub_id);
        }
        self.focused_row = Some(VisibleSourceRow::Subscription(sub_id));
        self.expanded_subs.contains(&sub_id)
    }

    pub fn delete_subscription(&mut self, sub_id: Uuid) -> bool {
        let before = self.subscriptions.len();
        self.subscriptions.retain(|s| s.id != sub_id);
        self.expanded_subs.remove(&sub_id);
        if self.subscriptions.len() != before {
            self.collection_revision = self.collection_revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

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
        self.focused_row = Some(VisibleSourceRow::Subscription(source_id));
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
        self.focused_row = Some(VisibleSourceRow::Node {
            subscription_id: source_sub,
            node_id: source_node,
        });
        Ok(self.collection_revision)
    }

    pub fn on_move_persisted(&mut self, revision: u64, result: Result<(), String>) {
        match result {
            Ok(()) => {
                if self.pending_move_revision == Some(revision) {
                    self.pending_move_revision = None;
                }
                self.committed_subscriptions = self.subscriptions.clone();
                self.last_error = None;
            }
            Err(err) => {
                self.last_error = Some(err);
                // Reconcile to committed order only if no newer edit superseded this move.
                if self.pending_move_revision == Some(revision)
                    && self.collection_revision == revision
                {
                    self.subscriptions = self.committed_subscriptions.clone();
                    self.pending_move_revision = None;
                }
            }
        }
    }

    /// Applies refreshed nodes via `reconcile_nodes`, preserving existing enable
    /// flags, node IDs, and subscription expansion state.
    pub fn apply_refresh(&mut self, sub_id: Uuid, fetched: Vec<ProxyNode>) -> bool {
        let Some(sub) = self.subscriptions.iter_mut().find(|s| s.id == sub_id) else {
            return false;
        };
        sub.nodes = reconcile_nodes(&sub.nodes, fetched);
        self.collection_revision = self.collection_revision.wrapping_add(1);
        true
    }

    /// Applies a keyed latency update without attaching to a recycled or
    /// duplicate-named row.
    pub fn apply_latency_sample(&mut self, sub_id: Uuid, node_id: Uuid, latency_ms: Option<u64>) {
        if let Some(sub) = self.subscriptions.iter_mut().find(|s| s.id == sub_id)
            && let Some(node) = sub.nodes.iter_mut().find(|n| n.id == node_id)
        {
            node.last_latency_ms = latency_ms;
        }
    }

    pub fn sort_by_latency(&mut self, sub_id: Uuid) {
        if let Some(sub) = self.subscriptions.iter_mut().find(|s| s.id == sub_id) {
            sub.nodes
                .sort_by_key(|n| n.last_latency_ms.unwrap_or(u64::MAX));
            self.collection_revision = self.collection_revision.wrapping_add(1);
        }
    }
}

/// First-run onboarding wizard controller.
#[derive(Debug, Clone)]
pub struct OnboardingWorkflow {
    pub detected_backends: Vec<DetectedBackend>,
    pub selected_backend: Option<BackendType>,
    pub import_url_input: String,
    pub install_guidance: Option<String>,
}

impl OnboardingWorkflow {
    pub fn detect() -> Self {
        Self::from_detected(detect_all())
    }

    pub fn from_detected(detected: Vec<DetectedBackend>) -> Self {
        let selected = detected
            .iter()
            .find(|b| b.is_available())
            .map(|b| b.backend_type);
        let install_guidance = if selected.is_none() {
            Some(all_install_guidance())
        } else {
            None
        };
        Self {
            detected_backends: detected,
            selected_backend: selected,
            import_url_input: String::new(),
            install_guidance,
        }
    }

    pub fn select_backend(&mut self, backend: BackendType) {
        if self
            .detected_backends
            .iter()
            .any(|b| b.backend_type == backend && b.is_available())
        {
            self.selected_backend = Some(backend);
        }
    }

    pub fn normalized_import_url(&self) -> Option<String> {
        let stripped = strip_v2raytun_import_prefix(&self.import_url_input);
        (!stripped.is_empty()).then_some(stripped)
    }

    /// Applies onboarding choices onto preloaded settings, preserving all
    /// unrelated preloaded fields.
    pub fn finish_preserving_settings(
        &self,
        preloaded: &AppSettings,
    ) -> Result<AppSettings, String> {
        let backend = self
            .selected_backend
            .ok_or_else(|| "select an installed backend before continuing".to_string())?;
        let mut next = preloaded.clone();
        next.backend.backend_type = backend;
        next.onboarding_complete = true;
        Ok(next)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingSaveOutcome {
    pub rolled_back: bool,
    pub error: Option<String>,
}

/// Preferences controller for all 6 pages with programmatic-sync suppression,
/// inline validation, and off-UI-thread TUN probe token guards.
#[derive(Debug, Clone)]
pub struct PreferencesWorkflow {
    pub committed: AppSettings,
    pub draft: AppSettings,
    pub routing: RoutingRuleSet,
    pub committed_routing: RoutingRuleSet,
    pub routing_revision: u64,
    pub pending_routing_saves: Vec<(u64, RoutingRuleSet)>,
    pub routing_clear_pending: Option<u64>,
    pub dialog_id: u64,
    pub draft_revision: u64,
    pub programmatic_sync: bool,
    pub emitted_writes: usize,
    pub listen_address_error: Option<String>,
    pub ports_error: Option<String>,
    pub keepalive_error: Option<String>,
    pub antidpi_error: Option<String>,
    pub antidpi_malformed_pending_confirm: bool,
    pub language_restart_notice: bool,
    pub tun_probe_generation: u64,
    pub tun_verdict: Option<String>,
}

impl PreferencesWorkflow {
    pub fn open(settings: AppSettings, routing: RoutingRuleSet, dialog_id: u64) -> Self {
        let committed_routing = routing.clone();
        Self {
            committed: settings.clone(),
            draft: settings,
            routing,
            committed_routing,
            routing_revision: 0,
            pending_routing_saves: Vec::new(),
            routing_clear_pending: None,
            dialog_id,
            draft_revision: 0,
            programmatic_sync: false,
            emitted_writes: 0,
            listen_address_error: None,
            ports_error: None,
            keepalive_error: None,
            antidpi_error: None,
            antidpi_malformed_pending_confirm: false,
            language_restart_notice: false,
            tun_probe_generation: 1,
            tun_verdict: None,
        }
    }

    pub fn set_language(&mut self, language: Language) -> bool {
        if self.programmatic_sync {
            return false;
        }
        if self.draft.language != language {
            self.draft.language = language;
            self.language_restart_notice = true;
            self.record_user_write();
            true
        } else {
            false
        }
    }

    pub fn apply_listen_address(&mut self, addr: &str) -> Result<(), String> {
        if self.programmatic_sync {
            return Ok(());
        }
        let trimmed = addr.trim();
        if let Err(err) = AppSettings::validate_listen_address(trimmed) {
            let msg = err.to_string();
            self.listen_address_error = Some(msg.clone());
            return Err(msg);
        }
        self.listen_address_error = None;
        if self.draft.listen_address != trimmed {
            self.draft.listen_address = trimmed.to_string();
            self.record_user_write();
        }
        Ok(())
    }

    pub fn set_ports(&mut self, socks_port: u16, http_port: u16) -> Result<(), String> {
        if self.programmatic_sync {
            return Ok(());
        }
        if socks_port == 0 || http_port == 0 {
            let msg = "proxy ports must be between 1 and 65535".to_string();
            self.ports_error = Some(msg.clone());
            return Err(msg);
        }
        if socks_port == http_port {
            let msg = "SOCKS5 and HTTP proxy ports must be distinct".to_string();
            self.ports_error = Some(msg.clone());
            return Err(msg);
        }
        self.ports_error = None;
        self.draft.socks_port = socks_port;
        self.draft.http_port = http_port;
        self.record_user_write();
        Ok(())
    }

    pub fn set_tcp_keepalive(&mut self, secs: u32) -> Result<(), String> {
        if self.programmatic_sync {
            return Ok(());
        }
        let mut candidate = self.draft.clone();
        candidate.tcp_keepalive_secs = secs;
        if let Err(err) = candidate.validate_tcp_keepalive() {
            let msg = err.to_string();
            self.keepalive_error = Some(msg.clone());
            return Err(msg);
        }
        self.keepalive_error = None;
        self.draft.tcp_keepalive_secs = secs;
        self.record_user_write();
        Ok(())
    }

    /// Applies a DNS provider preset under `programmatic_sync` so synced child
    /// widgets cannot re-enter and trigger duplicate writes.
    pub fn apply_dns_preset(&mut self, preset: &DnsProviderPreset) {
        self.programmatic_sync = true;
        self.draft.dns.apply_dns_preset(preset);
        self.programmatic_sync = false;
        self.record_user_write();
    }

    pub fn compute_effective_dns(&self, primary_node_address: Option<&str>) -> EffectiveDns {
        let enabled_rules: Vec<RoutingRule> = self
            .routing
            .rules()
            .iter()
            .filter(|r| r.enabled)
            .cloned()
            .collect();
        let hosts: Vec<&str> = primary_node_address.into_iter().collect();
        effective_dns(
            self.draft.backend.backend_type,
            &self.draft,
            &enabled_rules,
            &hosts,
        )
    }

    pub fn move_routing_rule(&mut self, from: usize, to: usize) -> Result<(), String> {
        if self.routing.move_rule(from, to) {
            self.routing_changed();
            Ok(())
        } else {
            Err("routing rule index out of bounds".to_string())
        }
    }

    pub fn apply_routing_preset(&mut self, preset_name: &str) -> Result<(), String> {
        let preset = builtin_presets()
            .into_iter()
            .find(|p| p.name == preset_name)
            .ok_or_else(|| format!("unknown preset: {preset_name}"))?;
        self.routing
            .apply_preset(&preset)
            .map_err(|err| err.to_string())?;
        self.routing_changed();
        Ok(())
    }

    pub fn sync_routing_rules(&mut self, routing: RoutingRuleSet) {
        if self.routing != routing {
            self.routing = routing;
            self.routing_changed();
        }
    }

    pub fn routing_runs(&self) -> Vec<Vec<Uuid>> {
        self.routing.runs()
    }

    pub fn routing_run_of(&self, id: &Uuid) -> Option<Vec<Uuid>> {
        self.routing.run_of(id)
    }

    pub fn routing_group_rule_count(&self, group: &str) -> usize {
        self.routing.group_rule_count(group)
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

    pub fn set_antidpi_inline_domains(
        &mut self,
        domains: Vec<String>,
        confirmed_replace_malformed: bool,
    ) -> Result<(), String> {
        if self.programmatic_sync {
            return Ok(());
        }
        let existing_malformed = self.draft.antidpi.validate_and_normalize_domains().is_err();
        if existing_malformed && !confirmed_replace_malformed {
            self.antidpi_malformed_pending_confirm = true;
            return Err("confirm replacing malformed inline domains".to_string());
        }
        let mut candidate = self.draft.antidpi.clone();
        candidate.domains = domains;
        match candidate.validate_and_normalize_domains() {
            Ok(normalized) => {
                self.draft.antidpi.domains = normalized;
                self.antidpi_error = None;
                self.antidpi_malformed_pending_confirm = false;
                self.record_user_write();
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.antidpi_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn begin_tun_probe(&mut self) -> u64 {
        self.tun_probe_generation = self.tun_probe_generation.wrapping_add(1);
        self.tun_probe_generation
    }

    pub fn complete_tun_probe(&mut self, generation: u64, verdict: String) -> bool {
        if generation != self.tun_probe_generation {
            return false;
        }
        self.tun_verdict = Some(verdict);
        true
    }

    /// Reverts the draft to the last committed settings while suppressing
    /// re-entrant write emissions.
    pub fn rollback_rejected_edit(&mut self, dialog_id: u64, revision: u64) -> bool {
        if self.dialog_id != dialog_id || self.draft_revision != revision {
            return false;
        }
        self.programmatic_sync = true;
        self.draft = self.committed.clone();
        self.programmatic_sync = false;
        true
    }

    pub fn on_commit_succeeded(&mut self, committed: AppSettings) {
        self.committed = committed.clone();
        self.programmatic_sync = true;
        self.draft = committed;
        self.programmatic_sync = false;
    }

    fn record_user_write(&mut self) {
        self.draft_revision = self.draft_revision.wrapping_add(1);
        self.emitted_writes += 1;
    }
}

/// Affected categories shown to the user before confirming Discard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscardPreview {
    pub categories: Vec<&'static str>,
}

/// Confirmed, revision-checked `Discard` workflow restoring only runtime-relevant
/// fields from `RuntimeConfigSnapshot` via `WorkspaceStore` while preserving
/// unrelated preferences and connection history.
pub fn preview_discard_categories(
    snapshot: &RuntimeConfigSnapshot,
    settings: &AppSettings,
    routing: &RoutingRuleSet,
    manual_nodes: &[ManualNode],
    subscriptions: &[Subscription],
) -> DiscardPreview {
    let mut categories = Vec::new();
    if snapshot.backend_type != settings.backend.backend_type
        || snapshot.binary_path != settings.backend.binary_path
        || snapshot.config_output_dir != settings.backend.config_output_dir
        || snapshot.socks_port != settings.socks_port
        || snapshot.http_port != settings.http_port
        || snapshot.listen_address != settings.listen_address
        || snapshot.auto_resolve_strategy != settings.auto_resolve_strategy
        || snapshot.idle_timeout_secs != settings.idle_timeout_secs
        || snapshot.ws_heartbeat_secs != settings.ws_heartbeat_secs
        || snapshot.tcp_keepalive_secs != settings.tcp_keepalive_secs
    {
        categories.push("Network");
    }
    if snapshot.dns != settings.dns {
        categories.push("DNS");
    }
    if snapshot.routing != *routing {
        categories.push("Routing");
    }
    if snapshot.tun != settings.tun {
        categories.push("TUN");
    }
    if snapshot.antidpi != settings.antidpi {
        categories.push("Anti-DPI");
    }
    if snapshot.manual_nodes != manual_nodes {
        categories.push("Nodes");
    }
    if !v2ray_rs_core::runtime_snapshot::subscriptions_runtime_state_eq(
        &snapshot.subscriptions,
        subscriptions,
    ) {
        categories.push("Subscriptions");
    }
    if snapshot.logging != settings.logging {
        categories.push("Logging");
    }
    DiscardPreview { categories }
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
        DnsRuleMatch, RuleAction, RuleMatch, ShadowsocksConfig, SubscriptionNode, TrojanConfig,
        ValidationError, VlessConfig, VmessConfig, builtin_dns_presets,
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
    fn config_preview_scopes_reveal_and_rejects_stale_async_reads() {
        let mut preview = ConfigPreviewController::default();
        let file_a = PathBuf::from("/tmp/v2ray-a.json");
        let file_b = PathBuf::from("/tmp/v2ray-b.json");
        let secret_a = r#"{"outbounds":[{"settings":{"vnext":[{"users":[{"id":"secret-a"}]}]}}]}"#;
        let secret_b = r#"{"outbounds":[{"settings":{"vnext":[{"users":[{"id":"secret-b"}]}]}}]}"#;

        // Open A, reveal, then switch to B before slow read A completes.
        let tok_a = preview.open(file_a.clone());
        preview.set_reveal(true);
        let tok_b = preview.set_path(file_b.clone());
        assert!(!preview.is_revealed(), "path switch must reset reveal");
        assert!(preview.complete_read(tok_b, Ok(secret_b.to_string())));
        assert!(!preview.complete_read(tok_a, Ok(secret_a.to_string())));
        let shown = preview.visible_and_accessible_text();
        assert!(!shown.contains("secret-a"));
        assert!(!shown.contains("secret-b"));
        assert!(shown.contains("********"));
        assert_eq!(preview.copy_path(), file_b.display().to_string());

        // Same-file refresh while revealed, then user turns reveal off mid-read.
        preview.set_reveal(true);
        let refresh_tok = preview.refresh().unwrap();
        preview.set_reveal(false);
        assert!(preview.complete_read(refresh_tok, Ok(secret_b.to_string())));
        assert!(!preview.visible_and_accessible_text().contains("secret-b"));

        // Close with pending read, reopen same file -> old read ignored & starts masked.
        let pending = preview.refresh().unwrap();
        preview.close();
        let reopened = preview.open(file_b);
        assert!(!preview.complete_read(pending, Ok(secret_b.to_string())));
        assert!(preview.complete_read(reopened, Ok("not-json".to_string())));
        assert_eq!(
            preview.visible_and_accessible_text(),
            INVALID_PREVIEW_NOTICE
        );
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
    fn config_preview_hides_raw_error_until_revealed() {
        let mut preview = ConfigPreviewController::default();
        let token = preview.open(PathBuf::from("/tmp/v2ray-stale.json"));
        assert!(preview.complete_read(token, Err("raw-secret-marker".into())));
        let masked = preview.visible_and_accessible_text();
        assert_eq!(masked, PREVIEW_ERROR_NOTICE);
        assert!(!masked.contains("raw-secret-marker"));
        preview.set_reveal(true);
        assert_eq!(
            preview.visible_and_accessible_text(),
            "raw-secret-marker".to_string()
        );
    }

    #[test]
    fn sources_preserve_identity_expansion_reject_invalid_drops_and_rollback_failed_moves() {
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
        wf.load(vec![s1, s2], Vec::new());

        assert!(wf.toggle_expanded(s1_id));
        let rev = wf.collection_revision;
        // Cross-subscription drop must be rejected without mutating either list.
        assert!(wf.move_node(s1_id, n1, s2_id, n3, rev).is_err());
        assert_eq!(wf.subscriptions[0].nodes.len(), 2);
        assert_eq!(wf.subscriptions[1].nodes.len(), 1);

        // Reorder subscriptions -> expansion follows s1_id by UUID, not index 0.
        let moved_rev = wf.move_subscription(s1_id, s2_id, rev).unwrap();
        assert_eq!(wf.subscriptions[1].id, s1_id);
        assert!(wf.expanded_subs.contains(&s1_id));
        assert!(!wf.expanded_subs.contains(&s2_id));

        // Stale revision drop is rejected.
        assert!(wf.move_subscription(s2_id, s1_id, rev).is_err());

        // Failed save restores committed order.
        wf.on_move_persisted(moved_rev, Err("disk full".into()));
        assert_eq!(wf.subscriptions[0].id, s1_id);
        assert!(wf.last_error.is_some());

        // Keyed latency attaches strictly by (sub_id, node_id).
        wf.apply_latency_sample(s1_id, n2, Some(25));
        wf.sort_by_latency(s1_id);
        assert_eq!(wf.subscriptions[0].nodes[0].id, n2);
        assert_eq!(wf.subscriptions[0].nodes[0].last_latency_ms, Some(25));
        assert_eq!(wf.subscriptions[1].nodes[0].last_latency_ms, None);
    }

    #[test]
    fn onboarding_strips_prefix_handles_missing_backend_and_preserves_settings() {
        let missing = OnboardingWorkflow::from_detected(Vec::new());
        assert!(missing.selected_backend.is_none());
        assert!(missing.install_guidance.is_some());
        assert!(
            missing
                .finish_preserving_settings(&AppSettings::default())
                .is_err()
        );

        let mut ok = OnboardingWorkflow::from_detected(vec![DetectedBackend {
            backend_type: BackendType::Xray,
            binary_path: PathBuf::from("/usr/bin/xray"),
            version: Some("1.8.0".into()),
            version_error: None,
        }]);
        ok.import_url_input = "  v2raytun://import/https://example.com/sub  ".into();
        assert_eq!(
            ok.normalized_import_url().as_deref(),
            Some("https://example.com/sub")
        );
        let preloaded = AppSettings {
            socks_port: 10999,
            ..AppSettings::default()
        };
        let finished = ok.finish_preserving_settings(&preloaded).unwrap();
        assert_eq!(finished.socks_port, 10999);
        assert!(finished.onboarding_complete);
    }

    #[test]
    fn preferences_validate_network_keepalive_dns_presets_antidpi_and_tun_probes() {
        let mut pref = PreferencesWorkflow::open(AppSettings::default(), RoutingRuleSet::new(), 1);

        // Listen address invalid -> corrected to IPv6 literal.
        assert!(pref.apply_listen_address("not-an-ip").is_err());
        assert!(pref.listen_address_error.is_some());
        assert!(pref.apply_listen_address("::1").is_ok());
        assert!(pref.listen_address_error.is_none());
        assert_eq!(pref.draft.listen_address, "::1");

        // Port collision rejected inline.
        assert!(pref.set_ports(10808, 10808).is_err());
        assert!(pref.ports_error.is_some());
        assert!(pref.set_ports(10808, 10809).is_ok());

        // TCP keepalive boundary values: 0, 600, 601, 32767 ok; 32768 rejected.
        for valid in [0, 600, 601, 32_767] {
            assert!(pref.set_tcp_keepalive(valid).is_ok(), "expected {valid} ok");
        }
        assert!(pref.set_tcp_keepalive(32_768).is_err());
        assert_eq!(pref.draft.tcp_keepalive_secs, 32_767);

        // DNS preset writes exactly once without re-entrant loop.
        let writes_before = pref.emitted_writes;
        let preset = builtin_dns_presets().into_iter().next().unwrap();
        pref.apply_dns_preset(&preset);
        assert_eq!(pref.emitted_writes, writes_before + 1);
        assert!(!pref.programmatic_sync);
        let eff = pref.compute_effective_dns(Some("example.com"));
        assert!(!eff.entries().is_empty());

        // Anti-DPI malformed inline domain replacement requires confirmation.
        pref.draft.antidpi.domains = vec!["bad domain!".into()];
        assert!(
            pref.set_antidpi_inline_domains(vec!["example.com".into()], false)
                .is_err()
        );
        assert!(pref.antidpi_malformed_pending_confirm);
        assert!(
            pref.set_antidpi_inline_domains(vec!["example.com".into()], true)
                .is_ok()
        );
        assert_eq!(pref.draft.antidpi.domains, vec!["example.com"]);

        // Stale TUN probe from older generation is ignored.
        let p1 = pref.begin_tun_probe();
        let p2 = pref.begin_tun_probe();
        assert!(!pref.complete_tun_probe(p1, "old".into()));
        assert!(pref.complete_tun_probe(p2, "ready".into()));
        assert_eq!(pref.tun_verdict.as_deref(), Some("ready"));

        // Rollback suppresses writes and checks dialog+revision identity.
        let writes_pre_rb = pref.emitted_writes;
        let cur_rev = pref.draft_revision;
        assert!(!pref.rollback_rejected_edit(999, cur_rev));
        assert!(pref.rollback_rejected_edit(1, cur_rev));
        assert_eq!(pref.emitted_writes, writes_pre_rb);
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

        let preview =
            preview_discard_categories(&snapshot, &saved_edited, &routing, &manual_nodes, &[]);
        assert_eq!(preview.categories, vec!["Network"]);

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
