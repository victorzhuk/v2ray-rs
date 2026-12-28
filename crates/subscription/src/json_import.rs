use std::collections::HashMap;

use chrono::Utc;
use serde_json::Value;
use uuid::Uuid;
use v2ray_rs_core::models::{
    DnsConfig, DnsProtocol, DnsRule, DnsRuleMatch, DnsServerConfig, DnsStrategy, GrpcSettings,
    H2Settings, HostOverride, ImportedProfile, ProxyNode, RoutingRule, RuleAction, RuleMatch,
    ShadowsocksConfig, SubscriptionNode, TlsSettings, TransportSettings, TrojanConfig, VlessConfig,
    VmessConfig, WsSettings, XhttpSettings, validate_dns_rule_match, validate_rule_match,
};

use crate::fetch::{decode_base64_tolerant, host_is_private_or_local, ip_is_private_or_local};
use crate::parser::{
    ImportResult, ParseError, SecurityMode, non_empty, parse_alter_id, parse_security_mode,
    truncate_raw, truncate_raw_to,
};

/// Config outbound protocols that never carry a proxy node.
const NON_PROXY_PROTOCOLS: &[&str] = &["freedom", "blackhole", "dns", "loopback"];
const MAX_RECORDED_SKIPPED: usize = 100;
const MAX_SKIPPED_ENTRY_CHARS: usize = 320;
const MAX_IMPORTED_RULES: usize = 1_024;
const MAX_IMPORTED_DNS_SERVERS: usize = 32;
const MAX_IMPORTED_DNS_RULES: usize = 1_024;
const MAX_IMPORTED_HOSTS: usize = 1_024;

#[derive(Default)]
struct SkipLog {
    entries: Vec<String>,
    omitted: usize,
}

impl SkipLog {
    fn push(&mut self, entry: String) {
        if self.entries.len() < MAX_RECORDED_SKIPPED {
            self.entries
                .push(truncate_raw_to(&entry, MAX_SKIPPED_ENTRY_CHARS));
        } else {
            self.omitted += 1;
        }
    }

    fn merge(&mut self, other: SkipLog) {
        for entry in other.entries {
            self.push(entry);
        }
        self.omitted += other.omitted;
    }

    fn into_entries(self) -> Vec<String> {
        let mut entries = self.entries;
        if self.omitted > 0 {
            entries.push(format!(
                "{} more skipped entries not recorded",
                self.omitted
            ));
        }
        entries
    }
}

pub struct JsonImport {
    pub result: ImportResult,
    pub profile: Option<ImportedProfile>,
}

/// Parses a v2rayTun/v2rayN/v2rayNG-style "config bundle" subscription body:
/// a JSON array (or single object) of complete backend configs, one per node,
/// sharing routing/DNS. Returns `None` when `raw` isn't this format, so the
/// caller falls back to the base64 URI-list path.
pub fn parse_json_subscription(raw: &str) -> Option<JsonImport> {
    if let Some(import) = parse_json_bundle_text(raw) {
        return Some(import);
    }

    let decoded = decode_base64_tolerant(raw.trim()).ok()?;
    let text = String::from_utf8(decoded).ok()?;
    parse_json_bundle_text(&text)
}

pub(crate) fn parse_json_bundle_text(text: &str) -> Option<JsonImport> {
    let elements = try_parse_bundle(text)?;
    if elements.is_empty() {
        return None;
    }

    let mut result = ImportResult::default();
    if elements.len() > crate::fetch::MAX_SUBSCRIPTION_LINES {
        result.record_error(
            "<bundle>".to_string(),
            ParseError::InvalidFormat(format!(
                "subscription bundle exceeds the maximum of {} entries",
                crate::fetch::MAX_SUBSCRIPTION_LINES
            )),
        );
        return Some(JsonImport {
            result,
            profile: None,
        });
    }

    let mut skipped = SkipLog::default();
    let profile_routing: Option<&Value> = elements[0].get("routing");
    let profile_dns: Option<&Value> = elements[0].get("dns");

    for (i, element) in elements.iter().enumerate() {
        let label = element
            .get("remarks")
            .and_then(Value::as_str)
            .and_then(non_empty)
            .unwrap_or_else(|| format!("entry {i}"));

        match import_node(element) {
            Ok(node) => match node.validate() {
                Ok(()) => {
                    result.nodes.push(SubscriptionNode::new(node));
                    if result.nodes.len() > crate::update::MAX_SUBSCRIPTION_NODES {
                        return Some(JsonImport {
                            result,
                            profile: None,
                        });
                    }
                }
                Err(e) => result.record_error(label, ParseError::InvalidFormat(e.to_string())),
            },
            Err(reason) => result.record_error(label, ParseError::InvalidFormat(reason)),
        }

        if i > 0 {
            if element.get("routing") != profile_routing {
                skipped.push(format!(
                    "entry {i}: routing differs from the shared profile, ignored"
                ));
            }
            if element.get("dns") != profile_dns {
                skipped.push(format!(
                    "entry {i}: dns differs from the shared profile, ignored"
                ));
            }
        }
    }

    let outbounds: &[Value] = elements[0]
        .get("outbounds")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let mut rules = Vec::new();
    if let Some(routing) = profile_routing {
        let (parsed_rules, rule_skips) = map_routing_rules(routing, outbounds);
        rules = parsed_rules;
        skipped.merge(rule_skips);
    }

    let mut dns_config = None;
    if let Some(dns) = profile_dns {
        let (parsed_dns, dns_skips) = map_dns_config(dns);
        dns_config = parsed_dns;
        skipped.merge(dns_skips);
    }

    if let Some(cfg) = &dns_config
        && let Err(e) = cfg.validate()
    {
        skipped.push(format!(
            "dns profile invalid, dropped: {}",
            truncate_raw(&e.to_string())
        ));
        dns_config = None;
    }

    let profile = ImportedProfile {
        rules,
        dns: dns_config,
        skipped: skipped.into_entries(),
        imported_at: Utc::now(),
    };

    Some(JsonImport {
        result,
        profile: Some(profile),
    })
}

fn try_parse_bundle(text: &str) -> Option<Vec<Value>> {
    if let Ok(array) = serde_json::from_str::<Vec<Value>>(text) {
        if !array.is_empty()
            && array.iter().all(Value::is_object)
            && array.iter().any(|item| item.get("outbounds").is_some())
        {
            return Some(array);
        }
        return None;
    }
    if let Ok(value @ Value::Object(_)) = serde_json::from_str::<Value>(text)
        && value.get("outbounds").is_some()
    {
        return Some(vec![value]);
    }
    None
}

fn import_node(element: &Value) -> Result<ProxyNode, String> {
    let outbounds = element
        .get("outbounds")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing outbounds array".to_string())?;

    let outbound = outbounds
        .iter()
        .find(|o| {
            let protocol = o.get("protocol").and_then(Value::as_str).unwrap_or("");
            !NON_PROXY_PROTOCOLS.contains(&protocol)
        })
        .ok_or_else(|| "no proxy outbound found".to_string())?;

    let protocol = outbound
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or("");
    let remark = element
        .get("remarks")
        .and_then(Value::as_str)
        .and_then(non_empty);
    let stream = outbound.get("streamSettings");
    let transport = stream.map(map_transport).transpose()?.unwrap_or_default();
    let tls = match stream {
        Some(stream) => map_tls(stream)?,
        None => None,
    };

    match protocol {
        "vless" => build_vless(outbound, remark, transport, tls),
        "vmess" => build_vmess(outbound, remark, transport, tls),
        "trojan" => build_trojan(outbound, remark, transport, tls),
        "shadowsocks" => build_ss(outbound, remark),
        other => Err(format!("unsupported protocol: {other}")),
    }
}

fn as_port(v: &Value) -> Option<u16> {
    v.as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

/// Xray-core 25.10.15 accepts the endpoint and user fields directly in
/// `settings`; 26.12.22 dropped the nested `vnext`/`servers` shapes.
fn endpoint_and_user<'a>(settings: &'a Value, nested: &str) -> (&'a Value, &'a Value) {
    let entry = &settings[nested][0];
    if entry.is_object() || !settings["address"].is_string() {
        return (entry, &entry["users"][0]);
    }
    (settings, settings)
}

fn build_vless(
    outbound: &Value,
    remark: Option<String>,
    transport: TransportSettings,
    tls: Option<TlsSettings>,
) -> Result<ProxyNode, String> {
    let (vnext, user) = endpoint_and_user(&outbound["settings"], "vnext");
    let address = vnext["address"]
        .as_str()
        .ok_or("vless: missing address")
        .map(crate::parser::normalize_host)?;
    let port = as_port(&vnext["port"]).ok_or("vless: missing port")?;
    let uuid = user["id"].as_str().unwrap_or_default().to_string();
    let encryption = user["encryption"].as_str().and_then(non_empty);
    let flow = user["flow"].as_str().and_then(non_empty);

    Ok(ProxyNode::Vless(VlessConfig {
        address,
        port,
        uuid,
        encryption,
        flow,
        transport,
        tls,
        remark,
    }))
}

fn build_vmess(
    outbound: &Value,
    remark: Option<String>,
    transport: TransportSettings,
    tls: Option<TlsSettings>,
) -> Result<ProxyNode, String> {
    let (vnext, user) = endpoint_and_user(&outbound["settings"], "vnext");
    let address = vnext["address"]
        .as_str()
        .ok_or("vmess: missing address")
        .map(crate::parser::normalize_host)?;
    let port = as_port(&vnext["port"]).ok_or("vmess: missing port")?;
    let uuid = user["id"].as_str().unwrap_or_default().to_string();
    let alter_id = parse_alter_id(user.get("alterId"))?;
    let security = user["security"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("auto")
        .to_string();

    Ok(ProxyNode::Vmess(VmessConfig {
        address,
        port,
        uuid,
        alter_id,
        security,
        transport,
        tls,
        remark,
    }))
}

fn build_trojan(
    outbound: &Value,
    remark: Option<String>,
    transport: TransportSettings,
    tls: Option<TlsSettings>,
) -> Result<ProxyNode, String> {
    let (server, _) = endpoint_and_user(&outbound["settings"], "servers");
    let address = server["address"]
        .as_str()
        .ok_or("trojan: missing address")
        .map(crate::parser::normalize_host)?;
    let port = as_port(&server["port"]).ok_or("trojan: missing port")?;
    let password = server["password"].as_str().unwrap_or_default().to_string();

    Ok(ProxyNode::Trojan(TrojanConfig {
        address,
        port,
        password,
        transport,
        tls,
        remark,
    }))
}

fn build_ss(outbound: &Value, remark: Option<String>) -> Result<ProxyNode, String> {
    let (server, _) = endpoint_and_user(&outbound["settings"], "servers");
    let address = server["address"]
        .as_str()
        .ok_or("shadowsocks: missing address")
        .map(crate::parser::normalize_host)?;
    let port = as_port(&server["port"]).ok_or("shadowsocks: missing port")?;
    let method = server["method"].as_str().unwrap_or_default().to_string();
    let password = server["password"].as_str().unwrap_or_default().to_string();

    Ok(ProxyNode::Shadowsocks(ShadowsocksConfig {
        address,
        port,
        method,
        password,
        remark,
    }))
}

fn map_transport(stream: &Value) -> Result<TransportSettings, String> {
    let network = stream
        .get("network")
        .and_then(Value::as_str)
        .unwrap_or("tcp");

    match network {
        "tcp" => Ok(TransportSettings::Tcp),
        "ws" => {
            let ws = &stream["wsSettings"];
            let path = ws["path"].as_str().unwrap_or_default().to_string();
            let host = ws["headers"]["Host"]
                .as_str()
                .and_then(non_empty)
                .or_else(|| ws["host"].as_str().and_then(non_empty));
            Ok(TransportSettings::Ws(WsSettings {
                path,
                host,
                headers: HashMap::new(),
            }))
        }
        "grpc" => {
            let grpc = &stream["grpcSettings"];
            let service_name = grpc["serviceName"].as_str().unwrap_or_default().to_string();
            let multi_mode = grpc["multiMode"].as_bool().unwrap_or(false);
            Ok(TransportSettings::Grpc(GrpcSettings {
                service_name,
                multi_mode,
            }))
        }
        "h2" | "http" => {
            let http = &stream["httpSettings"];
            let host = http["host"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .filter_map(non_empty)
                        .collect()
                })
                .unwrap_or_default();
            let path = http["path"].as_str().unwrap_or_default().to_string();
            Ok(TransportSettings::H2(H2Settings { host, path }))
        }
        "xhttp" | "splithttp" => {
            let xhttp = &stream["xhttpSettings"];
            let path = xhttp["path"].as_str().unwrap_or_default().to_string();
            let host = xhttp["host"].as_str().and_then(non_empty);
            let mode = xhttp["mode"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("auto")
                .to_string();
            Ok(TransportSettings::Xhttp(XhttpSettings { path, host, mode }))
        }
        other => Err(format!("unsupported transport: {other}")),
    }
}

fn map_tls(stream: &Value) -> Result<Option<TlsSettings>, String> {
    let raw_security = match stream.get("security") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(other) => return Err(format!("unknown security value: {other}")),
    };
    match parse_security_mode(raw_security, false)? {
        SecurityMode::None => Ok(None),
        SecurityMode::Tls => {
            let t = &stream["tlsSettings"];
            if t["allowInsecure"].as_bool().unwrap_or(false) {
                return Err("allowInsecure disables TLS certificate verification".into());
            }
            Ok(Some(TlsSettings {
                server_name: t["serverName"].as_str().and_then(non_empty),
                alpn: t["alpn"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
                verify: true,
                fingerprint: t["fingerprint"].as_str().and_then(non_empty),
                reality: false,
                public_key: None,
                short_id: None,
                spider_x: None,
            }))
        }
        SecurityMode::Reality => {
            let r = &stream["realitySettings"];
            Ok(Some(TlsSettings {
                server_name: r["serverName"].as_str().and_then(non_empty),
                alpn: Vec::new(),
                verify: true,
                fingerprint: r["fingerprint"].as_str().and_then(non_empty),
                reality: true,
                public_key: r["publicKey"].as_str().and_then(non_empty),
                short_id: r["shortId"].as_str().and_then(non_empty),
                spider_x: r["spiderX"].as_str().and_then(non_empty),
            }))
        }
    }
}

fn outbound_actions(outbounds: &[Value]) -> HashMap<String, RuleAction> {
    let mut actions = HashMap::new();
    for outbound in outbounds {
        let Some(tag) = outbound.get("tag").and_then(Value::as_str) else {
            continue;
        };
        let protocol = outbound
            .get("protocol")
            .and_then(Value::as_str)
            .unwrap_or("");
        let action = match protocol {
            "freedom" => RuleAction::Direct,
            "blackhole" => RuleAction::Block,
            // DNS hijack is app-owned; a provider's dns-out tag has no routing
            // equivalent, so rules targeting it are skipped instead of widened.
            p if !NON_PROXY_PROTOCOLS.contains(&p) => RuleAction::Proxy,
            _ => continue,
        };
        actions.insert(tag.to_string(), action);
    }
    actions
}

const ALLOWED_RULE_KEYS: &[&str] = &[
    "type",
    "outboundTag",
    "domain",
    "ip",
    "protocol",
    "port",
    "network",
    "ruleTag",
    "enabled",
];

/// Xray rule fields with no single-condition equivalent in the routing model,
/// or a meaning that would change silently when translated.
fn unsupported_rule_match(rule: &Value) -> Option<String> {
    let Some(obj) = rule.as_object() else {
        return Some("rule entry must be an object".to_string());
    };
    if let Some(kind_val) = obj.get("type") {
        let Some(kind) = kind_val.as_str() else {
            return Some("non-string rule type".to_string());
        };
        if kind != "field" {
            return Some(format!("unsupported rule type '{}'", truncate_raw(kind)));
        }
    }
    for key in obj.keys() {
        if !ALLOWED_RULE_KEYS.contains(&key.as_str()) {
            return Some(format!("unsupported matcher '{}'", truncate_raw(key)));
        }
    }
    None
}

/// `tcp,udp` selects every transport, so it adds no condition of its own.
fn network_is_tautological(spec: &str) -> bool {
    let mut saw_tcp = false;
    let mut saw_udp = false;
    let mut any = false;
    for part in spec.split(',').map(str::trim) {
        any = true;
        match part.to_ascii_lowercase().as_str() {
            "tcp" => saw_tcp = true,
            "udp" => saw_udp = true,
            _ => return false,
        }
    }
    any && saw_tcp && saw_udp
}

fn rule_axis_count(rule: &Value) -> usize {
    let has_strings = |key: &str| {
        rule.get(key)
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().any(Value::is_string))
    };
    let mut axes = 0;
    if has_strings("domain") {
        axes += 1;
    }
    if has_strings("ip") {
        axes += 1;
    }
    if has_strings("protocol") {
        axes += 1;
    }
    if rule.get("port").and_then(port_spec).is_some() {
        axes += 1;
    }
    if rule
        .get("network")
        .and_then(Value::as_str)
        .is_some_and(|spec| !network_is_tautological(spec))
    {
        axes += 1;
    }
    axes
}

struct RuleExpansion {
    rules: Vec<RoutingRule>,
    skipped: SkipLog,
    overflow: bool,
}

enum MatcherRefusal {
    Unsupported,
    ControlCharacters,
}

fn map_routing_rules(routing: &Value, outbounds: &[Value]) -> (Vec<RoutingRule>, SkipLog) {
    let mut expansion = RuleExpansion {
        rules: Vec::new(),
        skipped: SkipLog::default(),
        overflow: false,
    };
    let actions = outbound_actions(outbounds);

    let Some(raw_rules) = routing.get("rules").and_then(Value::as_array) else {
        return (expansion.rules, expansion.skipped);
    };

    for (i, rule) in raw_rules.iter().enumerate() {
        if let Some(reason) = unsupported_rule_match(rule) {
            expansion
                .skipped
                .push(format!("routing rule {i}: {reason}, dropped"));
            continue;
        }
        let axes = rule_axis_count(rule);
        if axes > 1 {
            expansion.skipped.push(format!(
                "routing rule {i}: combines {axes} match conditions, dropped"
            ));
            continue;
        }
        let Some(tag) = rule.get("outboundTag").and_then(Value::as_str) else {
            expansion
                .skipped
                .push(format!("routing rule {i}: missing outboundTag, ignored"));
            continue;
        };
        let Some(&action) = actions.get(tag) else {
            expansion.skipped.push(format!(
                "routing rule {i}: unknown outboundTag '{}', ignored",
                truncate_raw(tag)
            ));
            continue;
        };

        let mut matched_any = false;

        if let Some(domains) = rule.get("domain").and_then(Value::as_array) {
            for d in domains.iter().filter_map(Value::as_str) {
                matched_any = true;
                match domain_rule_match(d) {
                    Ok(m) => push_rule(&mut expansion, i, m, action),
                    Err(MatcherRefusal::Unsupported) => expansion.skipped.push(format!(
                        "routing rule {i}: unsupported domain matcher '{}', ignored",
                        truncate_raw(d)
                    )),
                    Err(MatcherRefusal::ControlCharacters) => expansion.skipped.push(format!(
                        "routing rule {i}: domain matcher contains control characters, ignored"
                    )),
                }
            }
        }
        if let Some(ips) = rule.get("ip").and_then(Value::as_array) {
            for ip in ips.iter().filter_map(Value::as_str) {
                matched_any = true;
                match ip_rule_match(ip) {
                    Some(m) => push_rule(&mut expansion, i, m, action),
                    None => expansion.skipped.push(format!(
                        "routing rule {i}: invalid ip matcher '{}', ignored",
                        truncate_raw(ip)
                    )),
                }
            }
        }
        if let Some(protocols) = rule.get("protocol").and_then(Value::as_array) {
            for p in protocols.iter().filter_map(Value::as_str) {
                matched_any = true;
                push_rule(
                    &mut expansion,
                    i,
                    RuleMatch::Protocol {
                        name: p.to_string(),
                    },
                    action,
                );
            }
        }
        if let Some(spec) = rule.get("port").and_then(port_spec) {
            matched_any = true;
            push_rule(&mut expansion, i, RuleMatch::Port { spec }, action);
        }
        if let Some(spec) = rule.get("network").and_then(Value::as_str)
            && !network_is_tautological(spec)
        {
            matched_any = true;
            push_rule(
                &mut expansion,
                i,
                RuleMatch::Network {
                    spec: spec.to_string(),
                },
                action,
            );
        }

        if expansion.overflow {
            expansion.skipped.push(format!(
                "routing profile exceeds the rule limit ({MAX_IMPORTED_RULES} rules maximum), dropped"
            ));
            return (Vec::new(), expansion.skipped);
        }

        if !matched_any {
            expansion.skipped.push(format!(
                "routing rule {i}: no supported match condition, ignored"
            ));
        }
    }

    (expansion.rules, expansion.skipped)
}

fn push_rule(exp: &mut RuleExpansion, idx: usize, match_condition: RuleMatch, action: RuleAction) {
    match validate_rule_match(&match_condition) {
        Ok(()) => {
            if exp.rules.len() >= MAX_IMPORTED_RULES {
                exp.overflow = true;
                return;
            }
            exp.rules.push(RoutingRule {
                id: Uuid::new_v4(),
                match_condition,
                action,
                enabled: true,
                group: None,
                via_node: None,
            });
        }
        Err(e) => exp.skipped.push(format!(
            "routing rule {idx}: {}, ignored",
            truncate_raw(&e.to_string())
        )),
    }
}

fn domain_rule_match(d: &str) -> Result<RuleMatch, MatcherRefusal> {
    if d.chars().any(char::is_control) {
        return Err(MatcherRefusal::ControlCharacters);
    }
    if ["regexp:", "ext:", "ext-domain:"]
        .iter()
        .any(|p| d.starts_with(p))
    {
        return Err(MatcherRefusal::Unsupported);
    }
    if let Some(rest) = d.strip_prefix("domain:") {
        Ok(RuleMatch::Domain {
            pattern: rest.to_string(),
        })
    } else if let Some(rest) = d.strip_prefix("full:") {
        Ok(RuleMatch::DomainFull {
            domain: rest.to_string(),
        })
    } else if let Some(rest) = d.strip_prefix("geosite:") {
        Ok(RuleMatch::GeoSite {
            category: rest.to_string(),
        })
    } else if let Some(rest) = d.strip_prefix("keyword:") {
        Ok(RuleMatch::DomainKeyword {
            keyword: rest.to_string(),
        })
    } else {
        Ok(RuleMatch::DomainKeyword {
            keyword: d.to_string(),
        })
    }
}

fn ip_rule_match(ip: &str) -> Option<RuleMatch> {
    if let Some(rest) = ip.strip_prefix("geoip:") {
        return Some(RuleMatch::GeoIp {
            country_code: rest.to_uppercase(),
        });
    }
    parse_cidr(ip).map(|cidr| RuleMatch::IpCidr { cidr })
}

fn parse_cidr(s: &str) -> Option<ipnet::IpNet> {
    if let Ok(net) = s.parse::<ipnet::IpNet>() {
        return Some(net);
    }
    s.parse::<std::net::IpAddr>().ok().map(|addr| match addr {
        std::net::IpAddr::V4(v4) => ipnet::IpNet::V4(ipnet::Ipv4Net::new(v4, 32).unwrap()),
        std::net::IpAddr::V6(v6) => ipnet::IpNet::V6(ipnet::Ipv6Net::new(v6, 128).unwrap()),
    })
}

fn port_spec(v: &Value) -> Option<String> {
    if let Some(n) = v.as_u64() {
        return Some(n.to_string());
    }
    v.as_str().map(str::to_string)
}

fn map_dns_config(dns: &Value) -> (Option<DnsConfig>, SkipLog) {
    let mut skipped = SkipLog::default();
    let Some(servers) = dns.get("servers").and_then(Value::as_array) else {
        return (None, skipped);
    };

    let mut dns_servers = Vec::new();
    let mut rules = Vec::new();

    for (i, server) in servers.iter().enumerate() {
        let (raw_address, object_port, domains) = match server {
            Value::String(s) => (s.clone(), None, Vec::new()),
            Value::Object(_) => {
                let Some(addr) = server.get("address").and_then(Value::as_str) else {
                    skipped.push(format!("dns server {i}: missing address, ignored"));
                    continue;
                };
                let object_port = match server.get("port") {
                    None | Some(Value::Null) => None,
                    Some(v) => match as_port(v) {
                        Some(p) if p > 0 => Some(p),
                        _ => {
                            skipped.push(format!("dns server {i}: invalid port, ignored"));
                            continue;
                        }
                    },
                };
                let domains = server
                    .get("domains")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                (addr.to_string(), object_port, domains)
            }
            _ => {
                skipped.push(format!("dns server {i}: unsupported shape, ignored"));
                continue;
            }
        };

        let (protocol, address, url_port) = match parse_xray_dns_server(&raw_address) {
            Ok(parsed) => parsed,
            Err(reason) => {
                skipped.push(format!(
                    "dns server {i} ('{}'): {reason}, ignored",
                    truncate_raw(&raw_address)
                ));
                continue;
            }
        };
        let port = object_port.or(url_port);
        if !valid_dns_address(&address) {
            skipped.push(format!(
                "dns server {i}: invalid address '{}', ignored",
                truncate_raw(&raw_address)
            ));
            continue;
        }
        let tag = format!("provider-{i}");

        for d in &domains {
            match dns_domain_rule_match(d) {
                Ok(m) => match validate_dns_rule_match(&m) {
                    Ok(()) => {
                        if rules.len() >= MAX_IMPORTED_DNS_RULES {
                            skipped.push(format!(
                                "dns profile exceeds the rule limit ({MAX_IMPORTED_DNS_RULES} rules maximum), dropped"
                            ));
                            return (None, skipped);
                        }
                        rules.push(DnsRule {
                            match_condition: m,
                            server_tag: tag.clone(),
                        });
                    }
                    Err(e) => skipped.push(format!(
                        "dns server {i}: invalid domain matcher '{}': {}, ignored",
                        truncate_raw(d),
                        truncate_raw(&e.to_string())
                    )),
                },
                Err(MatcherRefusal::Unsupported) => skipped.push(format!(
                    "dns server {i}: unsupported domain matcher '{}', ignored",
                    truncate_raw(d)
                )),
                Err(MatcherRefusal::ControlCharacters) => skipped.push(format!(
                    "dns server {i}: domain matcher contains control characters, ignored"
                )),
            }
        }

        if dns_servers.len() >= MAX_IMPORTED_DNS_SERVERS {
            skipped.push(format!(
                "dns profile exceeds the server limit ({MAX_IMPORTED_DNS_SERVERS} servers maximum), dropped"
            ));
            return (None, skipped);
        }
        dns_servers.push(DnsServerConfig {
            tag,
            protocol,
            address,
            port,
            detour: None,
        });
    }

    if dns_servers.is_empty() {
        return (None, skipped);
    }

    if let Some(hosts_obj) = dns.get("hosts").and_then(Value::as_object)
        && hosts_obj.len() > MAX_IMPORTED_HOSTS
    {
        skipped.push(format!(
            "dns profile exceeds the host limit ({MAX_IMPORTED_HOSTS} hosts maximum), dropped"
        ));
        return (None, skipped);
    }

    let hosts: Vec<HostOverride> = dns
        .get("hosts")
        .and_then(Value::as_object)
        .map(|obj| {
            obj.iter()
                .filter_map(|(domain, ip)| {
                    let Some(ip) = ip.as_str() else {
                        skipped.push(format!(
                            "dns host '{}': non-string address, ignored",
                            truncate_raw(domain)
                        ));
                        return None;
                    };
                    if let Ok(addr) = ip.parse::<std::net::IpAddr>()
                        && ip_is_private_or_local(addr)
                    {
                        skipped.push(format!(
                            "dns host '{}': non-public address, ignored",
                            truncate_raw(domain)
                        ));
                        return None;
                    }
                    if host_is_private_or_local(domain) {
                        skipped.push(format!(
                            "dns host '{}': local or private domain, ignored",
                            truncate_raw(domain)
                        ));
                        return None;
                    }
                    if !valid_host_domain(domain) || ip.parse::<std::net::IpAddr>().is_err() {
                        skipped.push(format!(
                            "dns host '{}': invalid entry, ignored",
                            truncate_raw(domain)
                        ));
                        return None;
                    }
                    Some(HostOverride {
                        domain: domain.clone(),
                        ip: ip.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let strategy = dns
        .get("queryStrategy")
        .and_then(Value::as_str)
        .map(dns_strategy_from_str)
        .unwrap_or_default();

    if dns.get("skipFallback").is_some() {
        skipped.push("dns.skipFallback has no model equivalent, dropped".to_string());
    }

    (
        Some(DnsConfig {
            enabled: true,
            strategy,
            servers: dns_servers,
            rules,
            fakeip: Default::default(),
            disable_cache: false,
            client_subnet: None,
            hosts,
            use_custom_rules: true,
        }),
        skipped,
    )
}

fn dns_strategy_from_str(s: &str) -> DnsStrategy {
    match s {
        "UseIPv4" => DnsStrategy::Ipv4Only,
        "UseIPv6" => DnsStrategy::Ipv6Only,
        "UseIPv6v4" => DnsStrategy::PreferIpv6,
        _ => DnsStrategy::PreferIpv4,
    }
}

fn dns_domain_rule_match(d: &str) -> Result<DnsRuleMatch, MatcherRefusal> {
    if d.chars().any(char::is_control) {
        return Err(MatcherRefusal::ControlCharacters);
    }
    if ["regexp:", "ext:", "ext-domain:"]
        .iter()
        .any(|p| d.starts_with(p))
    {
        return Err(MatcherRefusal::Unsupported);
    }
    if let Some(rest) = d.strip_prefix("domain:") {
        Ok(DnsRuleMatch::DomainSuffix {
            suffix: rest.to_string(),
        })
    } else if let Some(rest) = d.strip_prefix("full:") {
        Ok(DnsRuleMatch::DomainFull {
            domain: rest.to_string(),
        })
    } else if let Some(rest) = d.strip_prefix("geosite:") {
        Ok(DnsRuleMatch::GeoSite {
            category: rest.to_string(),
        })
    } else if let Some(rest) = d.strip_prefix("keyword:") {
        Ok(DnsRuleMatch::DomainKeyword {
            keyword: rest.to_string(),
        })
    } else {
        Ok(DnsRuleMatch::DomainKeyword {
            keyword: d.to_string(),
        })
    }
}

fn parse_xray_dns_server(raw: &str) -> Result<(DnsProtocol, String, Option<u16>), String> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("localhost") || trimmed.eq_ignore_ascii_case("fakedns") {
        return Err("unsupported pseudo-server".to_string());
    }
    if trimmed.contains("+local://") {
        return Err("unsupported '+local' server".to_string());
    }

    if trimmed.contains("://") {
        let parsed = url::Url::parse(trimmed).map_err(|_| "invalid server URL".to_string())?;
        let Some(host) = parsed.host_str() else {
            return Err("missing host in server URL".to_string());
        };
        let protocol = match parsed.scheme() {
            "https" => DnsProtocol::Doh,
            "h3" => DnsProtocol::H3,
            "tls" => DnsProtocol::Dot,
            "quic" => DnsProtocol::Doq,
            "tcp" => DnsProtocol::Tcp,
            _ => return Err("unsupported DNS scheme".to_string()),
        };
        if matches!(protocol, DnsProtocol::Doh | DnsProtocol::H3)
            && !matches!(parsed.path(), "" | "/" | "/dns-query")
        {
            return Err("unsupported custom DoH path".to_string());
        }
        let host = crate::parser::normalize_host(host);
        refuse_non_public_literal(&host)?;
        return Ok((protocol, host, parsed.port()));
    }

    refuse_non_public_literal(trimmed)?;
    Ok((DnsProtocol::Udp, trimmed.to_string(), None))
}

fn refuse_non_public_literal(address: &str) -> Result<(), String> {
    if crate::fetch::host_is_private_or_local(address) {
        return Err("non-public server address".to_string());
    }
    Ok(())
}

fn valid_dns_address(address: &str) -> bool {
    if address.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    valid_host_domain(address)
}

fn valid_host_domain(domain: &str) -> bool {
    if domain.is_empty() || domain.len() > 253 || domain.starts_with('.') || domain.ends_with('.') {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels
        .iter()
        .all(|label| !label.is_empty() && label.chars().all(|c| c.is_ascii_digit()))
    {
        return false;
    }
    labels.iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}
