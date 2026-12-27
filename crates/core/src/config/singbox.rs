use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::config::dns_plan::ResolvedDnsPlan;
use crate::config::{ConfigError, ConfigGenerator, ResolvedNodeSet, common::strip_suffix_wildcard};
use crate::geodata::canonical_rule_set_tag;
use crate::models::{
    AUTO_SPLIT_DOMESTIC_TAG, AUTO_SPLIT_REMOTE_TAG, AppSettings, BackendType, ConnectionNodeRef,
    DnsHijackMode, DnsProtocol, DnsRuleMatch, DnsStrategy, DnsValidationError, GrpcSettings,
    H2Settings, HostOverride, ProxyNode, RoutingRule, RuleAction, RuleMatch, ShadowsocksConfig,
    TransportSettings, TrojanConfig, TunConfig, ValidationError, VlessConfig, VmessConfig,
    WsSettings, normalize_domain_suffix,
};

const GEOIP_RULESET_URL: &str = "https://raw.githubusercontent.com/SagerNet/sing-geoip/rule-set";
const GEOSITE_RULESET_URL: &str =
    "https://raw.githubusercontent.com/SagerNet/sing-geosite/rule-set";

pub struct SingboxGenerator;

impl SingboxGenerator {
    /// Positional-slice entry point retained for callers that already hold a
    /// resolved candidate list.
    pub fn generate(
        &self,
        nodes: &[ProxyNode],
        rules: &[RoutingRule],
        settings: &AppSettings,
    ) -> Result<Value, ConfigError> {
        ConfigGenerator::generate(self, &ResolvedNodeSet::from_nodes(nodes)?, rules, settings)
    }
}

impl ConfigGenerator for SingboxGenerator {
    fn generate(
        &self,
        nodes: &ResolvedNodeSet<'_>,
        rules: &[RoutingRule],
        settings: &AppSettings,
    ) -> Result<Value, ConfigError> {
        if settings.dns.enabled {
            settings.dns.validate_server_detours()?;
        }
        assemble(&nodes.to_vec(), rules, settings)
    }
}

fn assemble(
    nodes: &[ProxyNode],
    rules: &[RoutingRule],
    settings: &AppSettings,
) -> Result<Value, ConfigError> {
    let first_proxy_tag = super::common::outbound_tag(&nodes[0], 0);
    let via_tags = super::v2ray::via_outbound_tags(nodes, rules);
    let route = build_route(rules, &first_proxy_tag, &via_tags, settings)?;
    let mut config = json!({
        "log": { "level": settings.logging.backend_level.singbox_level() },
        "inbounds": build_inbounds(settings),
        "outbounds": build_outbounds(nodes, settings)?,
        "route": route,
    });

    if settings.dns.enabled {
        config["dns"] = build_dns(rules, settings, &first_proxy_tag)?;
        if let Some(resolver) = default_domain_resolver_tag(settings) {
            config["route"]["default_domain_resolver"] = json!(resolver);
        }
    } else if settings.tun.enabled {
        // TUN must never depend on the OS resolver: with the DNS feature off,
        // derive a minimal trusted plane so hijack-dns and route resolution
        // have somewhere clean to go (poisoned ISP answers otherwise feed
        // geoip routing and direct dials).
        config["dns"] = derived_tun_dns(settings, &first_proxy_tag);
        config["route"]["default_domain_resolver"] = json!(DERIVED_DNS_TAG);
    }

    if settings.tun.enabled {
        config["route"]["auto_detect_interface"] = json!(true);
    }

    Ok(config)
}

const DERIVED_DNS_TAG: &str = "remote";
const HOSTS_SERVER_TAG: &str = "hosts";

fn derived_tun_dns(settings: &AppSettings, first_proxy_tag: &str) -> Value {
    let mut servers = Vec::new();
    let mut rules = Vec::new();

    // The connect-time pin is the only thing that resolves the proxy's own
    // hostname without the proxy, so it belongs on this path too - not just
    // on the one the DNS feature builds.
    if let Some(hosts) = hosts_server(settings) {
        servers.push(hosts);
        if let Some(rule) = hosts_rule(settings) {
            rules.push(rule);
        }
    }

    // TUN routes the OS resolver through the tunnel, so an unpinned proxy
    // hostname and excluded domains/processes must dial a direct resolver.
    servers.push(bootstrap_server());
    if !settings.tun.exclude_processes.is_empty() {
        rules.push(json!({
            "process_name": &settings.tun.exclude_processes,
            "server": BOOTSTRAP_RESOLVER_TAG,
        }));
    }
    if !settings.tun.exclude_domains.is_empty() {
        rules.push(json!({
            "domain_suffix": stripped_domains(&settings.tun.exclude_domains),
            "server": BOOTSTRAP_RESOLVER_TAG,
        }));
    }

    let doh = json!({
        "tag": DERIVED_DNS_TAG,
        "type": "https",
        "server": "1.1.1.1",
        "server_port": 443,
        "path": "/dns-query",
        "detour": first_proxy_tag,
    });
    servers.push(doh);

    let mut dns_config = json!({
        "strategy": strategy_str(settings.effective_dns_strategy()),
        "servers": servers,
        "rules": rules,
        "final": DERIVED_DNS_TAG,
    });

    if let Some(subnet) = &settings.dns.client_subnet {
        dns_config["client_subnet"] = json!(subnet);
    }

    if settings.dns.disable_cache {
        dns_config["disable_cache"] = json!(true);
    }

    dns_config
}

pub(crate) fn host_matches_singbox_strategy(host: &HostOverride, strategy: DnsStrategy) -> bool {
    match strategy {
        DnsStrategy::PreferIpv4 | DnsStrategy::PreferIpv6 => {
            host.ip.parse::<std::net::IpAddr>().is_ok()
        }
        DnsStrategy::Ipv4Only | DnsStrategy::Ipv6Only => host.matches_strategy(strategy),
    }
}

fn hosts_server(settings: &AppSettings) -> Option<Value> {
    if settings.dns.hosts.is_empty() {
        return None;
    }

    let mut predefined = serde_json::Map::new();
    for host in &settings.dns.hosts {
        if !host_matches_singbox_strategy(host, settings.effective_dns_strategy()) {
            continue;
        }
        predefined
            .entry(host.domain.clone())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .expect("predefined entries are arrays")
            .push(json!(host.ip));
    }

    if predefined.is_empty() {
        return None;
    }

    Some(json!({
        "tag": HOSTS_SERVER_TAG,
        "type": "hosts",
        "predefined": predefined,
    }))
}

fn hosts_rule(settings: &AppSettings) -> Option<Value> {
    let mut domains: Vec<&str> = Vec::new();
    for host in &settings.dns.hosts {
        if !host_matches_singbox_strategy(host, settings.effective_dns_strategy()) {
            continue;
        }
        if !domains.contains(&host.domain.as_str()) {
            domains.push(host.domain.as_str());
        }
    }
    (!domains.is_empty()).then(|| json!({ "domain": domains, "server": HOSTS_SERVER_TAG }))
}

/// Whether a `hosts` server will exist in the generated config and answer for
/// `host`. Dial-time resolution does not consult `dns.rules`, so an outbound
/// only reaches the pin by naming the server directly.
fn pinned_by_hosts(settings: &AppSettings, host: &str) -> bool {
    (settings.dns.enabled || settings.tun.enabled)
        && host.parse::<std::net::IpAddr>().is_err()
        && settings.dns.hosts.iter().any(|h| {
            h.domain == host && host_matches_singbox_strategy(h, settings.effective_dns_strategy())
        })
}

fn strategy_str(strategy: DnsStrategy) -> &'static str {
    match strategy {
        DnsStrategy::PreferIpv4 => "prefer_ipv4",
        DnsStrategy::PreferIpv6 => "prefer_ipv6",
        DnsStrategy::Ipv4Only => "ipv4_only",
        DnsStrategy::Ipv6Only => "ipv6_only",
    }
}

const BOOTSTRAP_RESOLVER_TAG: &str = "sys-dns-bootstrap";

fn bootstrap_server() -> Value {
    json!({
        "tag": BOOTSTRAP_RESOLVER_TAG,
        "type": "https",
        "server": "1.1.1.1",
        "server_port": 443,
        "path": "/dns-query",
    })
}

/// `route.default_domain_resolver` dials its server directly, so a candidate
/// must be an IP literal whose detour keeps it off the proxy chain: a
/// proxy-detoured resolver would dial the proxy to resolve the proxy's own
/// hostname and deadlock every connection. With no such server configured,
/// the local bootstrap resolver takes over.
fn default_domain_resolver_tag(settings: &AppSettings) -> Option<String> {
    settings
        .dns
        .servers
        .iter()
        .find(|s| {
            s.address.parse::<std::net::IpAddr>().is_ok()
                && (s.detour.is_none() || s.detours_direct())
        })
        .map(|s| s.tag.clone())
        .or_else(|| (!settings.dns.servers.is_empty()).then(|| BOOTSTRAP_RESOLVER_TAG.to_string()))
}

/// True when `route.default_domain_resolver` lands on the generated
/// `sys-dns-bootstrap` server. The Effective DNS summary must mirror the
/// generated `dns.servers`, so both call sites share this predicate instead
/// of restating the selection rule.
pub(crate) fn bootstrap_resolver_selected(settings: &AppSettings) -> bool {
    default_domain_resolver_tag(settings).as_deref() == Some(BOOTSTRAP_RESOLVER_TAG)
}

fn build_inbounds(settings: &AppSettings) -> Value {
    let mut inbounds = vec![
        json!({
            "type": "mixed",
            "tag": "mixed-in",
            "listen": settings.listen_address,
            "listen_port": settings.socks_port,
        }),
        json!({
            "type": "http",
            "tag": "http-in",
            "listen": settings.listen_address,
            "listen_port": settings.http_port,
        }),
    ];

    if settings.tun.enabled {
        inbounds.push(build_tun_inbound(&settings.tun));
    }

    Value::Array(inbounds)
}

fn build_tun_inbound(tun: &TunConfig) -> Value {
    let mut inbound = json!({
        "type": "tun",
        "tag": "tun-in",
        "interface_name": tun.interface_name,
        "address": tun.addresses(),
        "mtu": tun.mtu,
        "auto_route": true,
        "iproute2_table_index": v2ray_rs_tun_session::SINGBOX_ROUTE_TABLE,
        "strict_route": tun.strict_route,
        "stack": tun.stack,
    });

    if !tun.exclude_routes.is_empty() {
        inbound["route_exclude_address"] = json!(tun.exclude_routes);
    }

    inbound
}

fn build_outbounds(nodes: &[ProxyNode], settings: &AppSettings) -> Result<Value, ConfigError> {
    let mut outbounds: Vec<Value> = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| -> Result<Value, ConfigError> {
            let tag = super::common::outbound_tag(node, i);
            let mut out = build_outbound(node, &tag)?;
            // Naming the pin as this outbound's own resolver is what keeps the
            // proxy hostname off the resolver that is only reachable through
            // the proxy. An unpinned hostname under the derived TUN plane can
            // only dial the direct bootstrap resolver.
            if pinned_by_hosts(settings, node.address()) {
                out["domain_resolver"] = json!(HOSTS_SERVER_TAG);
            } else if !settings.dns.enabled
                && settings.tun.enabled
                && node.address().parse::<std::net::IpAddr>().is_err()
            {
                out["domain_resolver"] = json!(BOOTSTRAP_RESOLVER_TAG);
            }
            Ok(out)
        })
        .collect::<Result<_, _>>()?;

    outbounds.push(json!({
        "type": "direct",
        "tag": "direct",
    }));
    let secs = settings.tcp_keepalive_secs;
    if let Some(interval) = super::common::tcp_keepalive_interval(secs) {
        let idle = json!(format!("{secs}s"));
        let interval = json!(format!("{interval}s"));
        for outbound in &mut outbounds {
            outbound["tcp_keep_alive"] = idle.clone();
            outbound["tcp_keep_alive_interval"] = interval.clone();
        }
    } else {
        for outbound in &mut outbounds {
            outbound["disable_tcp_keep_alive"] = json!(true);
        }
    }
    outbounds.push(json!({
        "type": "block",
        "tag": "block",
    }));

    Ok(Value::Array(outbounds))
}

fn build_outbound(node: &ProxyNode, tag: &str) -> Result<Value, ConfigError> {
    match node {
        ProxyNode::Vless(c) => build_vless(c, tag),
        ProxyNode::Vmess(c) => build_vmess(c, tag),
        ProxyNode::Shadowsocks(c) => Ok(build_ss(c, tag)),
        ProxyNode::Trojan(c) => build_trojan(c, tag),
    }
}

/// Builds a single sing-box outbound for the given node and tag. Shared with
/// the Real Delay probe config generator so probes dial through the exact same
/// outbound shape as a normal run.
pub(crate) fn build_singbox_outbound(node: &ProxyNode, tag: &str) -> Result<Value, ConfigError> {
    build_outbound(node, tag)
}

fn build_vless(c: &VlessConfig, tag: &str) -> Result<Value, ConfigError> {
    let mut out = json!({
        "type": "vless",
        "tag": tag,
        "server": c.address,
        "server_port": c.port,
        "uuid": c.uuid,
    });

    if let Some(flow) = &c.flow
        && flow == "xtls-rprx-vision"
    {
        out["flow"] = json!(flow);
    }

    apply_transport(&mut out, c.remark.as_deref(), &c.address, &c.transport)?;
    apply_tls(&mut out, c.tls.as_ref());
    Ok(out)
}

fn build_vmess(c: &VmessConfig, tag: &str) -> Result<Value, ConfigError> {
    let mut out = json!({
        "type": "vmess",
        "tag": tag,
        "server": c.address,
        "server_port": c.port,
        "uuid": c.uuid,
        "alter_id": c.alter_id,
        "security": c.security,
    });

    apply_transport(&mut out, c.remark.as_deref(), &c.address, &c.transport)?;
    apply_tls(&mut out, c.tls.as_ref());
    Ok(out)
}

fn build_ss(c: &ShadowsocksConfig, tag: &str) -> Value {
    json!({
        "type": "shadowsocks",
        "tag": tag,
        "server": c.address,
        "server_port": c.port,
        "method": c.method,
        "password": c.password,
    })
}

fn build_trojan(c: &TrojanConfig, tag: &str) -> Result<Value, ConfigError> {
    let mut out = json!({
        "type": "trojan",
        "tag": tag,
        "server": c.address,
        "server_port": c.port,
        "password": c.password,
    });

    apply_transport(&mut out, c.remark.as_deref(), &c.address, &c.transport)?;
    apply_tls(&mut out, c.tls.as_ref());
    Ok(out)
}

fn apply_transport(
    out: &mut Value,
    remark: Option<&str>,
    address: &str,
    transport: &TransportSettings,
) -> Result<(), ConfigError> {
    match transport {
        TransportSettings::Tcp => {}
        TransportSettings::Ws(ws) => {
            out["transport"] = build_ws_transport(ws);
        }
        TransportSettings::Grpc(grpc) => {
            out["transport"] = build_grpc_transport(grpc);
        }
        TransportSettings::H2(h2) => {
            out["transport"] = build_h2_transport(h2);
        }
        TransportSettings::Xhttp(_) => {
            return Err(ConfigError::UnsupportedTransport {
                backend: BackendType::SingBox,
                node: remark.unwrap_or(address).to_string(),
            });
        }
    }
    Ok(())
}

fn build_ws_transport(ws: &WsSettings) -> Value {
    let mut transport = json!({
        "type": "ws",
        "path": ws.path,
    });
    let mut headers = ws.headers.clone();
    if let Some(host) = &ws.host
        && !headers.keys().any(|k| k.eq_ignore_ascii_case("host"))
    {
        headers.insert("Host".to_string(), host.clone());
    }
    if !headers.is_empty() {
        transport["headers"] = json!(headers);
    }
    transport
}

fn build_grpc_transport(grpc: &GrpcSettings) -> Value {
    json!({
        "type": "grpc",
        "service_name": grpc.service_name,
    })
}

fn build_h2_transport(h2: &H2Settings) -> Value {
    json!({
        "type": "http",
        "host": h2.host,
        "path": h2.path,
    })
}

fn apply_tls(out: &mut Value, tls: Option<&crate::models::TlsSettings>) {
    let Some(tls_cfg) = tls else { return };

    let mut tls_obj = json!({
        "enabled": true,
    });

    if let Some(sni) = &tls_cfg.server_name {
        tls_obj["server_name"] = json!(sni);
    }
    if !tls_cfg.alpn.is_empty() {
        tls_obj["alpn"] = json!(tls_cfg.alpn);
    }
    if !tls_cfg.verify {
        tls_obj["insecure"] = json!(true);
    }

    if tls_cfg.reality {
        let mut reality_obj = json!({ "enabled": true });
        if let Some(pbk) = &tls_cfg.public_key {
            reality_obj["public_key"] = json!(pbk);
        }
        if let Some(sid) = &tls_cfg.short_id {
            reality_obj["short_id"] = json!(sid);
        }
        tls_obj["reality"] = reality_obj;
    }

    if let Some(fp) = &tls_cfg.fingerprint {
        tls_obj["utls"] = json!({ "enabled": true, "fingerprint": fp.to_ascii_lowercase() });
    } else if tls_cfg.reality {
        tls_obj["utls"] = json!({ "enabled": true, "fingerprint": "chrome" });
    }

    out["tls"] = tls_obj;
}

fn build_dns(
    rules: &[RoutingRule],
    settings: &AppSettings,
    first_proxy_tag: &str,
) -> Result<Value, ConfigError> {
    let plan = ResolvedDnsPlan::resolve(settings, BackendType::SingBox, &[]);
    plan.warn_compat();
    let mut dns_config = json!({});

    dns_config["strategy"] = json!(strategy_str(settings.effective_dns_strategy()));

    let mut servers: Vec<Value> = Vec::new();

    if let Some(hosts) = hosts_server(settings) {
        servers.push(hosts);
    }

    for server_cfg in &plan.servers {
        let port = server_cfg.port_or_default();

        let mut server = match server_cfg.protocol {
            DnsProtocol::Udp => json!({
                "tag": server_cfg.tag,
                "type": "udp",
                "server": server_cfg.address,
                "server_port": port,
            }),
            DnsProtocol::Tcp => json!({
                "tag": server_cfg.tag,
                "type": "tcp",
                "server": server_cfg.address,
                "server_port": port,
            }),
            DnsProtocol::Doh => json!({
                "tag": server_cfg.tag,
                "type": "https",
                "server": server_cfg.address,
                "server_port": port,
                "path": "/dns-query",
            }),
            DnsProtocol::Dot => json!({
                "tag": server_cfg.tag,
                "type": "tls",
                "server": server_cfg.address,
                "server_port": port,
            }),
            DnsProtocol::Doq => json!({
                "tag": server_cfg.tag,
                "type": "quic",
                "server": server_cfg.address,
                "server_port": port,
            }),
            DnsProtocol::H3 => json!({
                "tag": server_cfg.tag,
                "type": "h3",
                "server": server_cfg.address,
                "server_port": port,
            }),
        };

        // Only a proxy detour is expressible. `detour: "direct"` names the
        // empty direct outbound, which sing-box refuses to start against
        // ("detour to an empty direct outbound makes no sense") while
        // `sing-box check` accepts it; a server with no detour is not
        // dispatched through the proxy chain in the first place.
        if server_cfg.detour.is_some() && !server_cfg.detours_direct() {
            server["detour"] = json!(first_proxy_tag);
        }

        // sing-box rejects a DNS server addressed by hostname at startup
        // ("missing domain resolver for domain server address") unless that
        // server carries its own `domain_resolver` dial field - the route-level
        // default_domain_resolver does not cover DNS server initialization
        // itself. `default_domain_resolver_tag` never returns this server's own
        // tag (it only picks an IP-literal server or the bootstrap), so no
        // self-reference is possible here.
        if server_cfg.address.parse::<std::net::IpAddr>().is_err()
            && let Some(resolver) = default_domain_resolver_tag(settings)
        {
            server["domain_resolver"] = json!(resolver);
        }

        servers.push(server);
    }

    if settings.dns.fakeip.enabled {
        servers.push(json!({
            "tag": "fakeip",
            "type": "fakeip",
            "inet4_range": settings.dns.fakeip.inet4_range,
            "inet6_range": settings.dns.fakeip.inet6_range,
        }));
    }

    let has_tun_exclusions = settings.tun.enabled
        && (!settings.tun.exclude_processes.is_empty() || !settings.tun.exclude_domains.is_empty());
    let exclusion_server_tag = has_tun_exclusions.then(|| {
        plan.singbox_direct_server()
            .map(|server| server.tag.clone())
            .unwrap_or_else(|| BOOTSTRAP_RESOLVER_TAG.to_string())
    });
    let need_bootstrap_server = bootstrap_resolver_selected(settings)
        || exclusion_server_tag.as_deref() == Some(BOOTSTRAP_RESOLVER_TAG);

    // Emitted when `bootstrap_resolver_selected` holds or when TUN exclusions
    // have no direct user server to target. Under TUN the OS resolver itself
    // routes through the tunnel, so the bootstrap must be a direct-dialed
    // anycast DoH endpoint; a `local` server would resolve through the very
    // tunnel it must escape.
    if need_bootstrap_server {
        if settings.tun.enabled {
            servers.push(bootstrap_server());
        } else {
            servers.push(json!({
                "tag": BOOTSTRAP_RESOLVER_TAG,
                "type": "local",
            }));
        }
    }

    let final_server = plan.first_tag().map(str::to_string);
    dns_config["final"] = json!(final_server);

    dns_config["servers"] = json!(servers);

    let mut tun_exclusion_rules: Vec<Value> = Vec::new();
    if let Some(direct_tag) = exclusion_server_tag {
        if !settings.tun.exclude_processes.is_empty() {
            tun_exclusion_rules.push(json!({
                "process_name": &settings.tun.exclude_processes,
                "server": &direct_tag,
            }));
        }
        if !settings.tun.exclude_domains.is_empty() {
            tun_exclusion_rules.push(json!({
                "domain_suffix": stripped_domains(&settings.tun.exclude_domains),
                "server": &direct_tag,
            }));
        }
    }

    let mut dns_rules: Vec<Value> = if settings.dns.use_custom_rules {
        let mut custom: Vec<Value> = Vec::with_capacity(settings.dns.rules.len());
        for rule in &settings.dns.rules {
            let value = match &rule.match_condition {
                DnsRuleMatch::GeoSite { category } => {
                    let Some(tag) = dns_geosite_tag(category) else {
                        return Err(ConfigError::InvalidDns(
                            DnsValidationError::InvalidRuleMatch(format!("geosite:{category}")),
                        ));
                    };
                    json!({
                        "rule_set": [tag],
                        "server": rule.server_tag,
                    })
                }
                DnsRuleMatch::DomainSuffix { suffix } => json!({
                    "domain_suffix": [strip_suffix_wildcard(normalize_domain_suffix(suffix))],
                    "server": rule.server_tag,
                }),
                DnsRuleMatch::DomainKeyword { keyword } => json!({
                    "domain_keyword": [keyword],
                    "server": rule.server_tag,
                }),
                DnsRuleMatch::DomainFull { domain } => json!({
                    "domain": [domain],
                    "server": rule.server_tag,
                }),
            };
            custom.push(value);
        }
        let mut all = tun_exclusion_rules;
        all.extend(custom);
        all
    } else {
        let mut remote_geosite: Vec<String> = Vec::new();
        let mut domestic_geosite: Vec<String> = Vec::new();
        let mut remote_domains: Vec<String> = Vec::new();
        let mut domestic_domains: Vec<String> = Vec::new();
        let mut remote_keywords: Vec<String> = Vec::new();
        let mut domestic_keywords: Vec<String> = Vec::new();
        let mut remote_full: Vec<String> = Vec::new();
        let mut domestic_full: Vec<String> = Vec::new();

        for rule in rules.iter().filter(|r| r.enabled) {
            match &rule.match_condition {
                RuleMatch::GeoSite { category } => {
                    let Some(tag) = dns_geosite_tag(category) else {
                        return Err(ConfigError::InvalidRule(
                            ValidationError::InvalidGeoSiteCategory(category.clone()),
                        ));
                    };
                    match rule.action {
                        RuleAction::Proxy => remote_geosite.push(tag),
                        RuleAction::Direct => domestic_geosite.push(tag),
                        RuleAction::Block => {}
                    }
                }
                RuleMatch::Domain { pattern } => match rule.action {
                    RuleAction::Proxy => {
                        remote_domains.push(strip_suffix_wildcard(pattern).to_string())
                    }
                    RuleAction::Direct => {
                        domestic_domains.push(strip_suffix_wildcard(pattern).to_string())
                    }
                    RuleAction::Block => {}
                },
                RuleMatch::DomainKeyword { keyword } => match rule.action {
                    RuleAction::Proxy => remote_keywords.push(keyword.clone()),
                    RuleAction::Direct => domestic_keywords.push(keyword.clone()),
                    RuleAction::Block => {}
                },
                RuleMatch::DomainFull { domain } => match rule.action {
                    RuleAction::Proxy => remote_full.push(domain.clone()),
                    RuleAction::Direct => domestic_full.push(domain.clone()),
                    RuleAction::Block => {}
                },
                _ => {}
            }
        }

        for (tag, skipped) in [
            (
                AUTO_SPLIT_REMOTE_TAG,
                remote_geosite.len()
                    + remote_domains.len()
                    + remote_keywords.len()
                    + remote_full.len(),
            ),
            (
                AUTO_SPLIT_DOMESTIC_TAG,
                domestic_geosite.len()
                    + domestic_domains.len()
                    + domestic_keywords.len()
                    + domestic_full.len(),
            ),
        ] {
            if !settings.dns.has_server_tag(tag)
                && let Some(warning) = super::common::skipped_derived_warning(tag, skipped)
            {
                log::warn!("{warning}");
            }
        }

        let mut derived_rules: Vec<Value> = Vec::new();
        if settings.dns.has_server_tag(AUTO_SPLIT_REMOTE_TAG) && !remote_geosite.is_empty() {
            derived_rules
                .push(json!({ "rule_set": remote_geosite, "server": AUTO_SPLIT_REMOTE_TAG }));
        }
        if settings.dns.has_server_tag(AUTO_SPLIT_REMOTE_TAG) && !remote_domains.is_empty() {
            derived_rules
                .push(json!({ "domain_suffix": remote_domains, "server": AUTO_SPLIT_REMOTE_TAG }));
        }
        if settings.dns.has_server_tag(AUTO_SPLIT_REMOTE_TAG) && !remote_keywords.is_empty() {
            derived_rules.push(
                json!({ "domain_keyword": remote_keywords, "server": AUTO_SPLIT_REMOTE_TAG }),
            );
        }
        if settings.dns.has_server_tag(AUTO_SPLIT_REMOTE_TAG) && !remote_full.is_empty() {
            derived_rules.push(json!({ "domain": remote_full, "server": AUTO_SPLIT_REMOTE_TAG }));
        }
        if settings.dns.has_server_tag(AUTO_SPLIT_DOMESTIC_TAG) && !domestic_geosite.is_empty() {
            derived_rules
                .push(json!({ "rule_set": domestic_geosite, "server": AUTO_SPLIT_DOMESTIC_TAG }));
        }
        if settings.dns.has_server_tag(AUTO_SPLIT_DOMESTIC_TAG) && !domestic_domains.is_empty() {
            derived_rules.push(
                json!({ "domain_suffix": domestic_domains, "server": AUTO_SPLIT_DOMESTIC_TAG }),
            );
        }
        if settings.dns.has_server_tag(AUTO_SPLIT_DOMESTIC_TAG) && !domestic_keywords.is_empty() {
            derived_rules.push(
                json!({ "domain_keyword": domestic_keywords, "server": AUTO_SPLIT_DOMESTIC_TAG }),
            );
        }
        if settings.dns.has_server_tag(AUTO_SPLIT_DOMESTIC_TAG) && !domestic_full.is_empty() {
            derived_rules
                .push(json!({ "domain": domestic_full, "server": AUTO_SPLIT_DOMESTIC_TAG }));
        }

        let mut all = tun_exclusion_rules;
        all.extend(derived_rules);
        all
    };

    if let Some(rule) = hosts_rule(settings) {
        dns_rules.insert(0, rule);
    }

    if settings.dns.fakeip.enabled {
        dns_rules.push(json!({ "query_type": ["A", "AAAA"], "server": "fakeip" }));
    }

    dns_config["rules"] = json!(dns_rules);

    if let Some(ref client_subnet) = settings.dns.client_subnet {
        dns_config["client_subnet"] = json!(client_subnet);
    }

    if settings.dns.disable_cache {
        dns_config["disable_cache"] = json!(true);
    }

    Ok(dns_config)
}

fn dns_geosite_tag(category: &str) -> Option<String> {
    canonical_rule_set_tag(&format!("geosite-{category}"))
}

fn dns_needs_rule_sets(settings: &AppSettings) -> bool {
    settings.dns.enabled
        && settings.dns.use_custom_rules
        && settings
            .dns
            .rules
            .iter()
            .any(|rule| matches!(&rule.match_condition, DnsRuleMatch::GeoSite { .. }))
}

fn build_route(
    rules: &[RoutingRule],
    first_proxy_tag: &str,
    via_tags: &[(ConnectionNodeRef, String)],
    settings: &AppSettings,
) -> Result<Value, ConfigError> {
    let enabled: Vec<&RoutingRule> = rules.iter().filter(|r| r.enabled).collect();

    let mut route_rules: Vec<Value> = Vec::new();

    let needs_protocol_sniff = enabled
        .iter()
        .any(|r| matches!(r.match_condition, RuleMatch::Protocol { .. }));
    if needs_protocol_sniff {
        // `protocol` rules match the sniffed protocol; mixed-in/http-in never
        // sniff on their own (tun-in gets its own sniff rule below).
        route_rules.push(json!({
            "inbound": ["mixed-in", "http-in"],
            "action": "sniff",
        }));
    }

    if settings.tun.enabled {
        route_rules.push(json!({
            "inbound": ["tun-in"],
            "action": "sniff",
        }));
        if settings.tun.dns_hijack == DnsHijackMode::Hijack {
            route_rules.push(json!({
                "protocol": "dns",
                "action": "hijack-dns",
            }));
        }

        if !settings.tun.exclude_processes.is_empty() {
            route_rules.push(json!({
                "process_name": &settings.tun.exclude_processes,
                "outbound": "direct",
            }));
        }
        if !settings.tun.exclude_domains.is_empty() {
            route_rules.push(json!({
                "domain_suffix": stripped_domains(&settings.tun.exclude_domains),
                "outbound": "direct",
            }));
        }
    }

    if enabled.is_empty() && route_rules.is_empty() && !dns_needs_rule_sets(settings) {
        return Ok(json!({ "rules": [] }));
    }

    let mut geoip_tags = BTreeSet::new();
    let mut geosite_tags = BTreeSet::new();

    for rule in &enabled {
        match &rule.match_condition {
            // "private" has no downloadable rule-set - build_route_rule emits
            // ip_is_private instead, so it must not be collected here.
            RuleMatch::GeoIp { country_code } if country_code.eq_ignore_ascii_case("private") => {}
            RuleMatch::GeoIp { country_code } => {
                if canonical_rule_set_tag(&format!("geoip-{country_code}")).is_none() {
                    return Err(ConfigError::InvalidRule(
                        ValidationError::InvalidCountryCode(country_code.clone()),
                    ));
                }
                geoip_tags.insert(country_code.to_lowercase());
            }
            RuleMatch::GeoSite { category } => {
                if canonical_rule_set_tag(&format!("geosite-{category}")).is_none() {
                    return Err(ConfigError::InvalidRule(
                        ValidationError::InvalidGeoSiteCategory(category.clone()),
                    ));
                }
                geosite_tags.insert(category.to_lowercase());
            }
            _ => {}
        }
    }

    if settings.dns.enabled && settings.dns.use_custom_rules {
        for rule in &settings.dns.rules {
            if let DnsRuleMatch::GeoSite { category } = &rule.match_condition {
                if dns_geosite_tag(category).is_none() {
                    return Err(ConfigError::InvalidDns(
                        DnsValidationError::InvalidRuleMatch(format!("geosite:{category}")),
                    ));
                }
                geosite_tags.insert(category.to_lowercase());
            }
        }
    }

    let mut rule_sets: Vec<Value> = Vec::new();

    // No download_detour: sing-box then downloads through the default outbound
    // (the proxy), the only path that works where GitHub is blocked. The field
    // is also deprecated in sing-box 1.14 and removed in 1.16.
    for tag in &geoip_tags {
        let full_tag = format!("geoip-{tag}");
        let Some(canonical) = canonical_rule_set_tag(&full_tag) else {
            continue;
        };
        rule_sets.push(json!({
            "type": "remote",
            "tag": canonical,
            "format": "binary",
            "url": format!("{GEOIP_RULESET_URL}/{canonical}.srs"),
        }));
    }
    for tag in &geosite_tags {
        let full_tag = format!("geosite-{tag}");
        let Some(canonical) = canonical_rule_set_tag(&full_tag) else {
            continue;
        };
        rule_sets.push(json!({
            "type": "remote",
            "tag": canonical,
            "format": "binary",
            "url": format!("{GEOSITE_RULESET_URL}/{canonical}.srs"),
        }));
    }

    let user_rules: Vec<Value> = enabled
        .iter()
        .map(|r| build_route_rule(r, first_proxy_tag, via_tags))
        .collect();
    route_rules.extend(user_rules);

    if rule_sets.is_empty() {
        Ok(json!({ "rules": route_rules }))
    } else {
        Ok(json!({
            "rule_set": rule_sets,
            "rules": route_rules,
        }))
    }
}

/// Merges connected-network prefixes into the TUN inbound's
/// `route_exclude_address`, after user validation of saved settings.
///
/// Explicit entries and their order are preserved verbatim, redundant ones
/// included; automatic prefixes are appended sorted, deduplicated, and only
/// for address families the TUN actually carries. `settings.tun.exclude_routes`
/// itself is never touched. A whole-address-space prefix is refused through
/// the same error a user-entered `/0` gets.
pub(crate) fn apply_connected_subnets(
    config: &mut Value,
    tun: &TunConfig,
    connected_subnets: &[ipnet::IpNet],
) -> Result<(), ConfigError> {
    let explicit: Vec<String> = config["inbounds"]
        .as_array()
        .and_then(|inbounds| {
            inbounds
                .iter()
                .find(|inbound| inbound["type"] == "tun")
                .and_then(|tun_inbound| {
                    tun_inbound["route_exclude_address"]
                        .as_array()
                        .map(|routes| {
                            routes
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                })
        })
        .unwrap_or_default();

    let active_families: Vec<bool> = tun
        .addresses()
        .iter()
        .filter_map(|cidr| cidr.parse::<ipnet::IpNet>().ok())
        .map(|net| matches!(net, ipnet::IpNet::V4(_)))
        .collect();
    let v4_active = active_families.contains(&true);
    let v6_active = active_families.contains(&false);

    let mut automatic: Vec<ipnet::IpNet> = connected_subnets
        .iter()
        .filter(|net| match net {
            ipnet::IpNet::V4(_) => v4_active,
            ipnet::IpNet::V6(_) => v6_active,
        })
        .copied()
        .collect();
    automatic.sort();
    automatic.dedup();
    for net in &automatic {
        if net.prefix_len() == 0 {
            return Err(ConfigError::InvalidTun(
                crate::models::ValidationError::ExcludeRouteCoversAll(net.to_string()),
            ));
        }
    }

    let explicit_nets: Vec<Option<ipnet::IpNet>> =
        explicit.iter().map(|route| route.parse().ok()).collect();
    let mut combined = explicit;
    combined.extend(
        automatic
            .into_iter()
            .filter(|net| {
                !explicit_nets
                    .iter()
                    .any(|candidate| candidate.as_ref() == Some(net))
            })
            .map(|net| net.to_string()),
    );

    if !combined.is_empty()
        && let Some(tun_inbound) = config["inbounds"]
            .as_array_mut()
            .and_then(|inbounds| inbounds.iter_mut().find(|inbound| inbound["type"] == "tun"))
    {
        tun_inbound["route_exclude_address"] = json!(combined);
    }
    Ok(())
}

/// Rewrites `route.rule_set` entries from `remote` to `local` wherever a
/// cached `.srs` file exists, so a run with fully cached geodata never needs
/// network access to start. `rule_sets_dir` must be absolute — sing-box
/// resolves a bare path against its own working directory.
pub(crate) fn apply_local_rule_sets(config: &mut Value, rule_sets_dir: &std::path::Path) {
    let Some(rule_sets) = config["route"]["rule_set"].as_array_mut() else {
        return;
    };

    for entry in rule_sets.iter_mut() {
        if entry["type"] != "remote" {
            continue;
        }
        let Some(tag) = entry["tag"].as_str().map(str::to_string) else {
            continue;
        };
        let local_path = rule_sets_dir.join(format!("{tag}.srs"));
        if !local_path.exists() {
            continue;
        }
        *entry = json!({
            "type": "local",
            "tag": tag,
            "format": "binary",
            "path": local_path,
        });
    }
}

fn stripped_domains(domains: &[String]) -> Vec<String> {
    domains
        .iter()
        .map(|d| super::common::strip_suffix_wildcard(d).to_string())
        .collect()
}

fn build_route_rule(
    rule: &RoutingRule,
    first_proxy_tag: &str,
    via_tags: &[(ConnectionNodeRef, String)],
) -> Value {
    let proxy_tag;
    let outbound = match rule.action {
        RuleAction::Proxy => {
            proxy_tag = super::v2ray::proxy_tag_for(rule, first_proxy_tag, via_tags);
            proxy_tag.as_str()
        }
        RuleAction::Direct => "direct",
        RuleAction::Block => "block",
    };

    match &rule.match_condition {
        // v2fly/xray bundle RFC 1918 private ranges as a "private" GeoIP
        // category; SagerNet's sing-geoip mirror ships no such .srs (404 -
        // there's nothing to download). sing-box has this as a dedicated
        // rule field instead.
        RuleMatch::GeoIp { country_code } if country_code.eq_ignore_ascii_case("private") => {
            json!({
                "ip_is_private": true,
                "outbound": outbound,
            })
        }
        RuleMatch::GeoIp { country_code } => json!({
            "rule_set": [format!("geoip-{}", country_code.to_lowercase())],
            "outbound": outbound,
        }),
        RuleMatch::GeoSite { category } => json!({
            "rule_set": [format!("geosite-{}", category.to_lowercase())],
            "outbound": outbound,
        }),
        RuleMatch::Domain { pattern } => json!({
            "domain_suffix": [strip_suffix_wildcard(pattern)],
            "outbound": outbound,
        }),
        RuleMatch::DomainKeyword { keyword } => json!({
            "domain_keyword": [keyword],
            "outbound": outbound,
        }),
        RuleMatch::DomainFull { domain } => json!({
            "domain": [domain],
            "outbound": outbound,
        }),
        RuleMatch::IpCidr { cidr } => json!({
            "ip_cidr": [cidr.to_string()],
            "outbound": outbound,
        }),
        RuleMatch::Protocol { name } => json!({
            "protocol": name,
            "outbound": outbound,
        }),
        RuleMatch::Port { spec } => {
            let mut obj = json!({ "outbound": outbound });
            let (ports, mut ranges) = split_port_spec(spec);
            // sing-box ANDs fields within a single rule, so mixing `port` and
            // `port_range` would match nothing; encode single ports as `p:p`.
            if !ranges.is_empty() {
                let mut all_ranges: Vec<String> =
                    ports.into_iter().map(|p| format!("{p}:{p}")).collect();
                all_ranges.append(&mut ranges);
                obj["port_range"] = json!(all_ranges);
            } else if !ports.is_empty() {
                obj["port"] = json!(ports);
            }
            obj
        }
        RuleMatch::Network { spec } => json!({
            "network": spec.split(',').collect::<Vec<_>>(),
            "outbound": outbound,
        }),
    }
}

/// Splits a `Port` match spec ("53", "1000-2000", "80,443") into sing-box's
/// separate `port` (single values) and `port_range` (colon-delimited strings)
/// fields.
fn split_port_spec(spec: &str) -> (Vec<u16>, Vec<String>) {
    let mut ports = Vec::new();
    let mut ranges = Vec::new();
    for part in spec.split(',') {
        match part.split_once('-') {
            Some((start, end)) => ranges.push(format!("{start}:{end}")),
            None => {
                if let Ok(port) = part.parse::<u16>() {
                    ports.push(port);
                }
            }
        }
    }
    (ports, ranges)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::test_fixtures::fixtures::*;
    use crate::models::*;

    #[test]
    fn singbox_keepalive_applies_to_dialing_outbounds() {
        let nodes = [ss_node(), vmess_node()];
        for tun in [false, true] {
            for (idle, interval) in [(0, ""), (3, "3s"), (30, "10s"), (120, "30s")] {
                let mut settings = AppSettings {
                    tcp_keepalive_secs: idle,
                    ..Default::default()
                };
                settings.tun.enabled = tun;
                let config = SingboxGenerator.generate(&nodes, &[], &settings).unwrap();
                let outbounds = config["outbounds"].as_array().unwrap();
                assert_eq!(outbounds.len(), 4);
                assert_eq!(outbounds[0]["type"], "shadowsocks");
                assert_eq!(outbounds[1]["type"], "vmess");
                assert_eq!(outbounds[2]["type"], "direct");
                assert_eq!(outbounds[3]["type"], "block");
                for outbound in &outbounds[..3] {
                    if idle == 0 {
                        assert_eq!(outbound["disable_tcp_keep_alive"], true);
                        assert!(outbound.get("tcp_keep_alive").is_none());
                        assert!(outbound.get("tcp_keep_alive_interval").is_none());
                    } else {
                        assert_eq!(outbound["tcp_keep_alive"], format!("{idle}s"));
                        assert_eq!(outbound["tcp_keep_alive_interval"], interval);
                        assert!(outbound.get("disable_tcp_keep_alive").is_none());
                    }
                }
                let block = &outbounds[3];
                assert!(block.get("tcp_keep_alive").is_none());
                assert!(block.get("tcp_keep_alive_interval").is_none());
                assert!(block.get("disable_tcp_keep_alive").is_none());
            }
        }
    }

    mod connected_subnets_merge {
        use super::*;
        use crate::models::ValidationError;
        use ipnet::IpNet;

        fn merged_config(extra: impl FnOnce(&mut AppSettings)) -> (Value, AppSettings) {
            let mut settings = default_settings();
            settings.tun.enabled = true;
            extra(&mut settings);
            let config = SingboxGenerator
                .generate(&[ss_node()], &[], &settings)
                .unwrap();
            (config, settings)
        }

        fn nets<const N: usize>(cidrs: [&str; N]) -> Vec<IpNet> {
            cidrs.iter().map(|c| c.parse().unwrap()).collect()
        }

        fn merged_routes(config: &Value) -> Vec<String> {
            config["inbounds"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["type"] == "tun")
                .unwrap()["route_exclude_address"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        }

        #[test]
        fn explicit_order_preserved_and_automatic_duplicates_suppressed() {
            let (mut config, settings) = merged_config(|s| {
                s.tun.exclude_routes = vec!["192.168.1.0/24".into(), "10.0.0.0/8".into()];
            });
            apply_connected_subnets(
                &mut config,
                &settings.tun,
                &nets(["172.17.0.0/16", "10.0.0.0/8"]),
            )
            .unwrap();

            assert_eq!(
                merged_routes(&config),
                ["192.168.1.0/24", "10.0.0.0/8", "172.17.0.0/16"]
            );
            // Saved settings are never touched by the merge.
            assert_eq!(settings.tun.exclude_routes.len(), 2);
        }

        #[test]
        fn automatic_entries_sorted_and_canonical() {
            let (mut config, settings) = merged_config(|_| ());
            apply_connected_subnets(
                &mut config,
                &settings.tun,
                &nets(["172.17.0.0/16", "10.1.0.0/16", "10.0.0.0/16"]),
            )
            .unwrap();

            assert_eq!(
                merged_routes(&config),
                ["10.0.0.0/16", "10.1.0.0/16", "172.17.0.0/16"]
            );
        }

        #[test]
        fn families_absent_from_tun_addresses_omitted() {
            let (mut config, settings) = merged_config(|_| ());
            apply_connected_subnets(
                &mut config,
                &settings.tun,
                &nets(["172.17.0.0/16", "fd00::/8"]),
            )
            .unwrap();

            assert_eq!(merged_routes(&config), ["172.17.0.0/16"]);
        }

        #[test]
        fn redundant_explicit_entries_preserved() {
            let (mut config, settings) = merged_config(|s| {
                s.tun.exclude_routes = vec!["172.17.0.0/16".into(), "172.17.0.0/16".into()];
            });
            apply_connected_subnets(&mut config, &settings.tun, &[]).unwrap();

            assert_eq!(merged_routes(&config), ["172.17.0.0/16", "172.17.0.0/16"]);
        }

        #[test]
        fn empty_combined_list_omits_field() {
            let (config, settings) = merged_config(|_| ());
            let tun = config["inbounds"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["type"] == "tun")
                .unwrap();
            assert!(tun.get("route_exclude_address").is_none());
            let _ = settings;
        }

        #[test]
        fn automatic_zero_prefix_rejected() {
            let (mut config, settings) = merged_config(|_| ());
            let err = apply_connected_subnets(&mut config, &settings.tun, &nets(["0.0.0.0/0"]))
                .unwrap_err();
            assert!(matches!(
                &err,
                ConfigError::InvalidTun(ValidationError::ExcludeRouteCoversAll(s))
                    if s == "0.0.0.0/0"
            ));
        }

        #[test]
        fn large_lists_accepted_without_truncation() {
            let explicit: Vec<String> = (0..256).map(|i| format!("10.{i}.0.0/24")).collect();
            let (mut config, settings) = merged_config(|s| {
                s.tun.exclude_routes = explicit;
            });
            let automatic: Vec<IpNet> = (0..2)
                .flat_map(|a| (0..256).map(move |b| format!("172.{a}.{b}.0/24")))
                .map(|c| c.parse().unwrap())
                .collect();
            apply_connected_subnets(&mut config, &settings.tun, &automatic).unwrap();

            assert_eq!(merged_routes(&config).len(), 768);
        }

        #[test]
        fn inactive_family_zero_prefix_not_rejected_but_active_one_is() {
            let (mut config, settings) = merged_config(|_| ());
            // IPv6 is inactive for the default TUN address set, so an IPv6 /0
            // is filtered out before the safety check and the merged list
            // stays empty: the field must remain omitted.
            apply_connected_subnets(&mut config, &settings.tun, &nets(["::/0"])).unwrap();
            let tun = config["inbounds"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["type"] == "tun")
                .unwrap();
            assert!(tun.get("route_exclude_address").is_none());
        }
    }

    #[test]
    fn test_singbox_error_on_empty() {
        let generator = SingboxGenerator;
        assert!(generator.generate(&[], &[], &default_settings()).is_err());
    }

    #[test]
    fn test_singbox_basic_structure() {
        let generator = SingboxGenerator;
        let config = generator
            .generate(&[ss_node()], &[], &default_settings())
            .unwrap();

        assert!(config["log"].is_object());
        assert!(config["inbounds"].is_array());
        assert!(config["outbounds"].is_array());
        assert!(config["route"].is_object());
    }

    #[test]
    fn singbox_log_maps_levels_and_ignores_connection_log() {
        let expected = [
            (BackendLogLevel::Error, "error"),
            (BackendLogLevel::Warning, "warn"),
            (BackendLogLevel::Info, "info"),
            (BackendLogLevel::Debug, "debug"),
        ];
        for (backend_level, level) in expected {
            for connection_log in [false, true] {
                let settings = AppSettings {
                    logging: LoggingSettings {
                        backend_level,
                        connection_log,
                    },
                    ..default_settings()
                };
                let config = SingboxGenerator
                    .generate(&[ss_node()], &[], &settings)
                    .unwrap();
                assert_eq!(config["log"], json!({ "level": level }));
            }
        }
    }

    #[test]
    fn test_singbox_mixed_inbound() {
        let generator = SingboxGenerator;
        let config = generator
            .generate(&[ss_node()], &[], &default_settings())
            .unwrap();

        let inbounds = config["inbounds"].as_array().unwrap();
        assert_eq!(inbounds.len(), 2);
        assert_eq!(inbounds[0]["type"], "mixed");
        assert_eq!(inbounds[0]["listen_port"], 1080);
        assert_eq!(inbounds[1]["type"], "http");
        assert_eq!(inbounds[1]["listen_port"], 1081);
    }

    #[test]
    fn test_singbox_inbound_listen_address_default_loopback() {
        let generator = SingboxGenerator;
        let config = generator
            .generate(&[ss_node()], &[], &default_settings())
            .unwrap();

        let inbounds = config["inbounds"].as_array().unwrap();
        assert_eq!(inbounds[0]["listen"], "127.0.0.1");
        assert_eq!(inbounds[1]["listen"], "127.0.0.1");
    }

    #[test]
    fn test_singbox_inbound_listen_address_from_settings() {
        let generator = SingboxGenerator;
        let mut settings = default_settings();
        settings.listen_address = "192.168.1.10".to_string();
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let inbounds = config["inbounds"].as_array().unwrap();
        assert_eq!(inbounds[0]["listen"], "192.168.1.10");
        assert_eq!(inbounds[1]["listen"], "192.168.1.10");
        // ports unchanged
        assert_eq!(inbounds[0]["listen_port"], 1080);
        assert_eq!(inbounds[1]["listen_port"], 1081);
    }

    #[test]
    fn test_singbox_mixed_inbound_udp_enabled() {
        let generator = SingboxGenerator;
        let config = generator
            .generate(&[ss_node()], &[], &default_settings())
            .unwrap();

        assert_eq!(config["inbounds"][0]["type"], "mixed");
        // sing-box `mixed` inbound supports UDP implicitly; assert we did not
        // emit `udp_disabled: true` which would silently break UDP-over-SOCKS.
        let disabled = config["inbounds"][0].get("udp_disabled");
        assert!(
            !matches!(disabled, Some(v) if v == &json!(true)),
            "udp_disabled must not be true on mixed inbound, got {:?}",
            disabled
        );
    }

    fn tun_inbound(config: &Value) -> Option<&Value> {
        config["inbounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["type"] == "tun")
    }

    #[test]
    fn test_singbox_tun_inbound_emitted_when_enabled() {
        let mut settings = default_settings();
        settings.tun.enabled = true;

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        let tun = tun_inbound(&config).expect("tun inbound missing");
        assert_eq!(tun["auto_route"], true);
        assert_eq!(tun["address"], json!(["172.19.0.1/30"]));
        assert_eq!(tun["mtu"], 1500);
        assert_eq!(tun["stack"], "system");
        assert_eq!(tun["strict_route"], true);
        assert_eq!(tun["interface_name"], "tun0");
        assert!(
            tun.get("dns_mode").is_none(),
            "dns_mode removed in sing-box 1.13+"
        );
        assert!(
            tun.get("sniff").is_none(),
            "legacy sniff field removed in sing-box 1.13.0"
        );

        assert_eq!(config["route"]["auto_detect_interface"], true);
        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert_eq!(route_rules[0]["inbound"], json!(["tun-in"]));
        assert_eq!(route_rules[0]["action"], "sniff");
    }

    #[test]
    fn test_singbox_tun_hijack_dns_rule_when_dns_enabled_and_hijack_mode() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.enabled = true;

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert_eq!(route_rules[0]["action"], "sniff");
        assert_eq!(route_rules[1]["protocol"], "dns");
        assert_eq!(route_rules[1]["action"], "hijack-dns");
    }

    #[test]
    fn test_singbox_tun_profile_dns_overrides_disabled_global_dns() {
        let mut sub = Subscription::new_from_url("Provider", "https://example.com/sub");
        sub.nodes = vec![SubscriptionNode::new(vless_node())];
        sub.use_imported_profile = true;
        sub.imported_profile = Some(ImportedProfile {
            rules: vec![],
            dns: Some(DnsConfig {
                enabled: true,
                servers: vec![DnsServerConfig {
                    tag: "provider-dns".into(),
                    protocol: DnsProtocol::Doh,
                    address: "1.1.1.1".into(),
                    port: None,
                    detour: None,
                }],
                ..DnsConfig::default()
            }),
            skipped: vec![],
            imported_at: chrono::Utc::now(),
        });
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: sub.nodes[0].id,
        };

        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.enabled = false;

        let (rules, effective) = resolve_effective_config(&node_ref, &[sub], &[], &settings);
        assert!(
            effective.dns.enabled,
            "provider dns must override a disabled global dns"
        );

        let config = SingboxGenerator
            .generate(&[vless_node()], &rules, &effective)
            .unwrap();

        assert_eq!(config["route"]["default_domain_resolver"], "provider-dns");
        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert!(route_rules.iter().any(|r| r["action"] == "hijack-dns"));
    }

    #[test]
    fn test_singbox_tun_with_dns_disabled_derives_dns_plane() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.enabled = false;

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        let servers = config["dns"]["servers"].as_array().unwrap();
        assert_eq!(servers.len(), 2);
        let bootstrap = servers
            .iter()
            .find(|s| s["tag"] == BOOTSTRAP_RESOLVER_TAG)
            .expect("bootstrap resolver missing from derived dns plane");
        assert_eq!(bootstrap["type"], "https");
        assert_eq!(bootstrap["server"], "1.1.1.1");
        assert!(bootstrap.get("detour").is_none());
        let remote = servers
            .iter()
            .find(|s| s["tag"] == DERIVED_DNS_TAG)
            .expect("derived remote server missing");
        assert_eq!(remote["type"], "https");
        assert_eq!(remote["server"], "1.1.1.1");
        assert_eq!(remote["detour"], "proxy-0-Test SS");
        assert_eq!(config["dns"]["final"], remote["tag"]);
        assert_eq!(config["route"]["default_domain_resolver"], remote["tag"]);

        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert!(route_rules.iter().any(|r| r["action"] == "hijack-dns"));
    }

    #[test]
    fn test_singbox_no_derived_dns_without_tun() {
        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &default_settings())
            .unwrap();

        assert!(config.get("dns").is_none());
        assert!(config["route"].get("default_domain_resolver").is_none());
    }

    #[test]
    fn test_singbox_no_hijack_dns_rule_when_hijack_mode_native() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.enabled = true;
        settings.tun.dns_hijack = DnsHijackMode::Native;

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert!(!route_rules.iter().any(|r| r["action"] == "hijack-dns"));
    }

    #[test]
    fn test_singbox_tun_includes_ipv6_address() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.tun.address_v6 = Some("fd00::1/126".to_string());

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        let tun = tun_inbound(&config).unwrap();
        assert_eq!(tun["address"], json!(["172.19.0.1/30", "fd00::1/126"]));
    }

    #[test]
    fn test_singbox_tun_excluded_routes_mapped() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.tun.exclude_routes = vec!["192.168.0.0/16".to_string()];

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        let tun = tun_inbound(&config).unwrap();
        assert_eq!(tun["route_exclude_address"], json!(["192.168.0.0/16"]));
    }

    #[test]
    fn test_singbox_no_tun_inbound_when_disabled() {
        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &default_settings())
            .unwrap();

        assert!(tun_inbound(&config).is_none());
        assert!(config["route"].get("auto_detect_interface").is_none());
    }

    #[test]
    fn test_singbox_ss_outbound() {
        let generator = SingboxGenerator;
        let config = generator
            .generate(&[ss_node()], &[], &default_settings())
            .unwrap();

        let out = &config["outbounds"][0];
        assert_eq!(out["type"], "shadowsocks");
        assert_eq!(out["server"], "ss.example.com");
        assert_eq!(out["method"], "aes-256-gcm");
    }

    #[test]
    fn test_singbox_vless_with_ws_tls() {
        let generator = SingboxGenerator;
        let config = generator
            .generate(&[vless_node()], &[], &default_settings())
            .unwrap();

        let out = &config["outbounds"][0];
        assert_eq!(out["type"], "vless");
        assert_eq!(out["transport"]["type"], "ws");
        assert_eq!(out["transport"]["path"], "/ws");
        assert_eq!(out["tls"]["enabled"], true);
        assert_eq!(out["tls"]["server_name"], "example.com");
    }

    #[test]
    fn test_singbox_ws_lowercase_host_header_wins_over_node_host() {
        let node = ProxyNode::Vless(VlessConfig {
            transport: TransportSettings::Ws(WsSettings {
                path: "/ws".into(),
                host: Some("cdn.example.com".into()),
                headers: [("host".to_string(), "front.example.com".to_string())].into(),
            }),
            ..match vless_node() {
                ProxyNode::Vless(v) => v,
                _ => unreachable!(),
            }
        });
        let config = SingboxGenerator
            .generate(&[node], &[], &default_settings())
            .unwrap();

        let headers = config["outbounds"][0]["transport"]["headers"]
            .as_object()
            .unwrap();
        let hosts: Vec<_> = headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("host"))
            .collect();
        assert_eq!(hosts.len(), 1, "{headers:?}");
        assert_eq!(headers["host"], "front.example.com");
    }

    #[test]
    fn test_singbox_trojan_outbound() {
        let generator = SingboxGenerator;
        let config = generator
            .generate(&[trojan_node()], &[], &default_settings())
            .unwrap();

        let out = &config["outbounds"][0];
        assert_eq!(out["type"], "trojan");
        assert_eq!(out["password"], "trojan-pass");
        assert_eq!(out["tls"]["enabled"], true);
    }

    #[test]
    fn test_singbox_direct_block_outbounds() {
        let generator = SingboxGenerator;
        let config = generator
            .generate(&[ss_node()], &[], &default_settings())
            .unwrap();

        let outbounds = config["outbounds"].as_array().unwrap();
        let tags: Vec<&str> = outbounds
            .iter()
            .map(|o| o["tag"].as_str().unwrap())
            .collect();
        assert!(tags.contains(&"direct"));
        assert!(tags.contains(&"block"));
    }

    #[test]
    fn test_apply_local_rule_sets_cached_tag_becomes_local() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("geoip-ru.srs"), b"fake").unwrap();

        let mut config = json!({
            "route": {
                "rule_set": [
                    {"type": "remote", "tag": "geoip-ru", "format": "binary", "url": "https://example.com/geoip-ru.srs"},
                ],
            },
        });

        apply_local_rule_sets(&mut config, tmp.path());

        let entry = &config["route"]["rule_set"][0];
        assert_eq!(entry["type"], "local");
        assert_eq!(entry["format"], "binary");
        assert_eq!(entry["tag"], "geoip-ru");
        assert!(entry.get("url").is_none());
        let path = entry["path"].as_str().unwrap();
        assert!(std::path::Path::new(path).is_absolute());
        assert!(path.ends_with("geoip-ru.srs"));
    }

    #[test]
    fn test_apply_local_rule_sets_uncached_tag_stays_remote() {
        let tmp = tempfile::TempDir::new().unwrap();

        let mut config = json!({
            "route": {
                "rule_set": [
                    {"type": "remote", "tag": "geoip-ru", "format": "binary", "url": "https://example.com/geoip-ru.srs"},
                ],
            },
        });

        apply_local_rule_sets(&mut config, tmp.path());

        let entry = &config["route"]["rule_set"][0];
        assert_eq!(entry["type"], "remote");
        assert_eq!(entry["url"], "https://example.com/geoip-ru.srs");
    }

    #[test]
    fn test_apply_local_rule_sets_mixed_set() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("geoip-ru.srs"), b"fake").unwrap();

        let mut config = json!({
            "route": {
                "rule_set": [
                    {"type": "remote", "tag": "geoip-ru", "format": "binary", "url": "https://example.com/geoip-ru.srs"},
                    {"type": "remote", "tag": "geosite-google", "format": "binary", "url": "https://example.com/geosite-google.srs"},
                ],
            },
        });

        apply_local_rule_sets(&mut config, tmp.path());

        let rule_sets = config["route"]["rule_set"].as_array().unwrap();
        assert_eq!(rule_sets[0]["type"], "local");
        assert_eq!(rule_sets[1]["type"], "remote");
    }

    #[test]
    fn test_singbox_geoip_route() {
        let generator = SingboxGenerator;
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::GeoIp {
                country_code: "RU".into(),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let config = generator
            .generate(&[ss_node()], &rules, &default_settings())
            .unwrap();

        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert_eq!(route_rules.len(), 1);
        assert_eq!(route_rules[0]["rule_set"][0], "geoip-ru");
        assert_eq!(route_rules[0]["outbound"], "direct");

        let rule_sets = config["route"]["rule_set"].as_array().unwrap();
        assert_eq!(rule_sets.len(), 1);
        assert_eq!(rule_sets[0]["type"], "remote");
        assert_eq!(rule_sets[0]["tag"], "geoip-ru");
        assert_eq!(rule_sets[0]["format"], "binary");
        assert!(
            rule_sets[0]["url"]
                .as_str()
                .unwrap()
                .contains("geoip-ru.srs")
        );
        assert!(
            rule_sets[0].get("download_detour").is_none(),
            "download_detour must be absent so rule-sets download via the default (proxy) outbound"
        );
    }

    #[test]
    fn test_singbox_rejects_rule_sets_with_invalid_tags() {
        let generator = SingboxGenerator;
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::GeoSite {
                category: "bad/tag".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let result = generator.generate(&[ss_node()], &rules, &default_settings());

        assert!(matches!(
            result,
            Err(ConfigError::InvalidRule(
                ValidationError::InvalidGeoSiteCategory(_)
            ))
        ));
    }

    #[test]
    fn singbox_keeps_bang_geosite_rules() {
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::GeoSite {
                category: "category-ai-!cn".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let config = SingboxGenerator
            .generate(&[ss_node()], &rules, &default_settings())
            .unwrap();

        let rule_sets = config["route"]["rule_set"].as_array().unwrap();
        assert!(
            rule_sets
                .iter()
                .any(|r| r["tag"] == "geosite-category-ai-!cn"),
            "bang geosite tag missing from rule_set: {rule_sets:?}"
        );
        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert!(
            route_rules.iter().any(|r| {
                r["rule_set"]
                    .as_array()
                    .is_some_and(|tags| tags.iter().any(|t| t == "geosite-category-ai-!cn"))
            }),
            "routing rule lost its bang geosite reference: {route_rules:?}"
        );
    }

    #[test]
    fn test_singbox_geosite_route() {
        let generator = SingboxGenerator;
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::GeoSite {
                category: "google".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let config = generator
            .generate(&[ss_node()], &rules, &default_settings())
            .unwrap();

        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert_eq!(route_rules[0]["rule_set"][0], "geosite-google");
    }

    #[test]
    fn test_singbox_xhttp_unsupported_transport() {
        let generator = SingboxGenerator;
        let result = generator.generate(&[xhttp_node()], &[], &default_settings());

        match result {
            Err(ConfigError::UnsupportedTransport { backend, node }) => {
                assert_eq!(backend, BackendType::SingBox);
                assert_eq!(node, "Test XHTTP");
            }
            other => panic!("expected UnsupportedTransport, got {other:?}"),
        }
    }

    #[test]
    fn test_singbox_domain_route_stays_suffix() {
        let generator = SingboxGenerator;
        let rules = vec![
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::Domain {
                    pattern: "example.com".into(),
                },
                action: RuleAction::Proxy,
                enabled: true,
                group: None,
                via_node: None,
            },
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::Domain {
                    pattern: "*.google.com".into(),
                },
                action: RuleAction::Proxy,
                enabled: true,
                group: None,
                via_node: None,
            },
        ];

        let config = generator
            .generate(&[ss_node()], &rules, &default_settings())
            .unwrap();

        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert_eq!(route_rules[0]["domain_suffix"][0], "example.com");
        assert_eq!(route_rules[1]["domain_suffix"][0], "google.com");
    }

    #[test]
    fn test_singbox_domain_keyword_route() {
        let generator = SingboxGenerator;
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::DomainKeyword {
                keyword: "sina".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let config = generator
            .generate(&[ss_node()], &rules, &default_settings())
            .unwrap();

        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert_eq!(route_rules[0]["domain_keyword"][0], "sina");
    }

    #[test]
    fn test_singbox_domain_full_route() {
        let generator = SingboxGenerator;
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::DomainFull {
                domain: "example.com".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let config = generator
            .generate(&[ss_node()], &rules, &default_settings())
            .unwrap();

        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert_eq!(route_rules[0]["domain"][0], "example.com");
    }

    #[test]
    fn test_singbox_protocol_route_and_sniff() {
        let generator = SingboxGenerator;
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::Protocol {
                name: "bittorrent".into(),
            },
            action: RuleAction::Block,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let config = generator
            .generate(&[ss_node()], &rules, &default_settings())
            .unwrap();

        let route_rules = config["route"]["rules"].as_array().unwrap();
        let sniff_rule = route_rules
            .iter()
            .find(|r| r["action"] == "sniff")
            .expect("sniff rule missing for protocol match");
        assert_eq!(sniff_rule["inbound"], json!(["mixed-in", "http-in"]));

        let protocol_rule = route_rules
            .iter()
            .find(|r| r.get("protocol").is_some())
            .unwrap();
        assert_eq!(protocol_rule["protocol"], "bittorrent");
        assert_eq!(protocol_rule["outbound"], "block");
    }

    #[test]
    fn test_singbox_port_route() {
        let generator = SingboxGenerator;
        let rules = vec![
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::Port {
                    spec: "80,443,1000-2000".into(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            },
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::Port {
                    spec: "53,853".into(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            },
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::Port {
                    spec: "3000-3010".into(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            },
        ];

        let config = generator
            .generate(&[ss_node()], &rules, &default_settings())
            .unwrap();

        let port_rules: Vec<&Value> = config["route"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r.get("port").is_some() || r.get("port_range").is_some())
            .collect();
        assert_eq!(port_rules.len(), 3);
        assert!(port_rules[0].get("port").is_none());
        assert_eq!(
            port_rules[0]["port_range"],
            json!(["80:80", "443:443", "1000:2000"])
        );
        assert_eq!(port_rules[1]["port"], json!([53, 853]));
        assert!(port_rules[1].get("port_range").is_none());
        assert!(port_rules[2].get("port").is_none());
        assert_eq!(port_rules[2]["port_range"], json!(["3000:3010"]));
    }

    #[test]
    fn test_singbox_network_route() {
        let generator = SingboxGenerator;
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::Network {
                spec: "tcp,udp".into(),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let config = generator
            .generate(&[ss_node()], &rules, &default_settings())
            .unwrap();

        let route_rules = config["route"]["rules"].as_array().unwrap();
        let network_rule = route_rules
            .iter()
            .find(|r| r.get("network").is_some())
            .unwrap();
        assert_eq!(network_rule["network"], json!(["tcp", "udp"]));
    }

    #[test]
    fn test_singbox_dns_custom_rules_domain_keyword_and_full() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.use_custom_rules = true;
        settings.dns.rules = vec![
            DnsRule {
                match_condition: DnsRuleMatch::DomainKeyword {
                    keyword: "sina".to_string(),
                },
                server_tag: "remote".to_string(),
            },
            DnsRule {
                match_condition: DnsRuleMatch::DomainFull {
                    domain: "example.com".to_string(),
                },
                server_tag: "domestic".to_string(),
            },
            DnsRule {
                match_condition: DnsRuleMatch::DomainSuffix {
                    suffix: "*.google.com".to_string(),
                },
                server_tag: "remote".to_string(),
            },
        ];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let rules = config["dns"]["rules"].as_array().unwrap();
        let keyword_rule = rules
            .iter()
            .find(|r| r.get("domain_keyword").is_some())
            .unwrap();
        assert_eq!(keyword_rule["domain_keyword"], json!(["sina"]));

        let full_rule = rules.iter().find(|r| r["server"] == "domestic").unwrap();
        assert_eq!(full_rule["domain"], json!(["example.com"]));

        let suffix_rule = rules
            .iter()
            .find(|r| r.get("domain_suffix").is_some())
            .unwrap();
        assert_eq!(suffix_rule["domain_suffix"], json!(["google.com"]));
    }

    #[test]
    fn test_singbox_multiple_nodes() {
        let generator = SingboxGenerator;
        let nodes = vec![vless_node(), ss_node(), trojan_node()];
        let config = generator
            .generate(&nodes, &[], &default_settings())
            .unwrap();

        let outbounds = config["outbounds"].as_array().unwrap();
        assert_eq!(outbounds.len(), 5);
    }

    #[test]
    fn test_singbox_disabled_rules_excluded() {
        let generator = SingboxGenerator;
        let rules = vec![
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::GeoIp {
                    country_code: "RU".into(),
                },
                action: RuleAction::Direct,
                enabled: false,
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

        let config = generator
            .generate(&[ss_node()], &rules, &default_settings())
            .unwrap();

        let route_rules = config["route"]["rules"].as_array().unwrap();
        assert_eq!(route_rules.len(), 1);
    }

    #[test]
    fn test_dns_udp_server() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "dns-udp".to_string(),
            protocol: DnsProtocol::Udp,
            address: "8.8.8.8".to_string(),
            port: None,
            detour: None,
        }];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let servers = config["dns"]["servers"].as_array().unwrap();
        let udp_server = servers.iter().find(|s| s["tag"] == "dns-udp").unwrap();
        assert_eq!(udp_server["type"], "udp");
        assert_eq!(udp_server["server"], "8.8.8.8");
        assert_eq!(udp_server["server_port"], 53);
    }

    #[test]
    fn test_dns_default_domain_resolver_picks_ip_literal_server() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![
            DnsServerConfig {
                tag: "domain-server".to_string(),
                protocol: DnsProtocol::Doh,
                address: "dns.google".to_string(),
                port: None,
                detour: None,
            },
            DnsServerConfig {
                tag: "ip-server".to_string(),
                protocol: DnsProtocol::Udp,
                address: "8.8.8.8".to_string(),
                port: None,
                detour: None,
            },
        ];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        assert_eq!(config["route"]["default_domain_resolver"], "ip-server");
    }

    #[test]
    fn test_dns_default_domain_resolver_falls_back_to_bootstrap_when_all_servers_are_hostnames() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "domain-server".to_string(),
            protocol: DnsProtocol::Doh,
            address: "dns.google".to_string(),
            port: None,
            detour: None,
        }];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        // "domain-server" can't resolve its own hostname (circular) - sing-box
        // rejects that config at startup with "missing domain resolver for
        // domain server address". Must fall back to a local bootstrap instead.
        assert_eq!(
            config["route"]["default_domain_resolver"],
            BOOTSTRAP_RESOLVER_TAG
        );
        let servers = config["dns"]["servers"].as_array().unwrap();
        let bootstrap = servers
            .iter()
            .find(|s| s["tag"] == BOOTSTRAP_RESOLVER_TAG)
            .expect("bootstrap resolver server must be present in dns.servers");
        assert_eq!(bootstrap["type"], "local");
    }

    #[test]
    fn test_dns_no_bootstrap_injected_when_ip_literal_server_present() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "ip-server".to_string(),
            protocol: DnsProtocol::Doh,
            address: "1.1.1.1".to_string(),
            port: None,
            detour: None,
        }];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        assert_eq!(config["route"]["default_domain_resolver"], "ip-server");
        let servers = config["dns"]["servers"].as_array().unwrap();
        assert!(
            !servers.iter().any(|s| s["tag"] == BOOTSTRAP_RESOLVER_TAG),
            "no bootstrap should be injected when a resolvable server already exists"
        );
    }

    /// `DnsConfig::default()` and every builtin preset put the proxy-detoured
    /// DoH "remote" server first and a direct IP-literal "domestic" server
    /// second. The resolver must pick "domestic": picking "remote" makes the
    /// proxy dial itself to resolve its own hostname.
    #[test]
    fn test_dns_default_resolver_skips_proxy_detoured_remote_across_default_and_presets() {
        let mut configs = vec![DnsConfig {
            enabled: true,
            ..DnsConfig::default()
        }];
        configs.extend(crate::models::builtin_dns_presets().iter().map(|preset| {
            let mut dns = DnsConfig::default();
            dns.apply_dns_preset(preset);
            dns
        }));
        assert_eq!(
            configs.len(),
            1 + crate::models::builtin_dns_presets().len(),
            "coverage must span the default config and every builtin preset"
        );

        for dns in configs {
            let mut settings = default_settings();
            settings.dns = dns;
            let config = SingboxGenerator
                .generate(&[ss_node()], &[], &settings)
                .unwrap();

            assert_eq!(
                config["route"]["default_domain_resolver"], "domestic",
                "resolver must skip the proxy-detoured 'remote' server"
            );
            let servers = config["dns"]["servers"].as_array().unwrap();
            assert!(
                servers.iter().all(|s| s["tag"] != BOOTSTRAP_RESOLVER_TAG),
                "the direct 'domestic' server makes the bootstrap unnecessary"
            );
        }
    }

    /// A setup with only proxy-detoured IP-literal servers (single custom DoH
    /// behind the proxy) has no dialable resolver at all; the bootstrap must be
    /// emitted and selected, while `dns.final` stays on "remote". Without TUN
    /// it is the OS `local` resolver; under TUN the OS resolver routes through
    /// the tunnel, so the bootstrap must be a direct-dialed anycast DoH
    /// endpoint and no `local` server may appear anywhere in `dns.servers`.
    #[test]
    fn test_dns_proxy_only_ip_doh_servers_fall_back_to_bootstrap() {
        for (tun_enabled, bootstrap_type) in [(false, "local"), (true, "https")] {
            let mut settings = default_settings();
            settings.tun.enabled = tun_enabled;
            settings.dns.enabled = true;
            settings.dns.servers = vec![DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: Some("proxy".to_string()),
            }];

            let config = SingboxGenerator
                .generate(&[ss_node()], &[], &settings)
                .unwrap();

            assert_eq!(
                config["route"]["default_domain_resolver"],
                BOOTSTRAP_RESOLVER_TAG
            );
            assert_eq!(config["dns"]["final"], "remote");
            let servers = config["dns"]["servers"].as_array().unwrap();
            if tun_enabled {
                assert!(
                    servers.iter().all(|s| s["type"] != "local"),
                    "no local resolver may be emitted under TUN"
                );
            }
            let bootstrap = servers
                .iter()
                .find(|s| s["tag"] == BOOTSTRAP_RESOLVER_TAG)
                .expect(
                    "bootstrap resolver must be emitted when every IP server detours via proxy",
                );
            assert_eq!(bootstrap["type"], bootstrap_type);
            assert!(
                bootstrap.get("detour").is_none(),
                "the bootstrap must dial outside the tunnel"
            );
            if tun_enabled {
                assert_eq!(bootstrap["server"], "1.1.1.1");
                assert_eq!(bootstrap["server_port"], 443);
                assert_eq!(bootstrap["path"], "/dns-query");
            }
        }
    }

    /// A hostname-addressed direct server must not inherit a proxy-detoured
    /// resolver: resolving dns.google through "remote" dials the proxy before
    /// the proxy itself can be dialed. Both the route default and the
    /// hostname server's own `domain_resolver` must land on the bootstrap,
    /// `local` without TUN and the direct DoH endpoint under TUN.
    #[test]
    fn test_dns_hostname_direct_server_resolves_via_bootstrap_not_via_proxy_detoured_server() {
        for tun_enabled in [false, true] {
            let mut settings = default_settings();
            settings.tun.enabled = tun_enabled;
            settings.dns.enabled = true;
            settings.dns.servers = vec![
                DnsServerConfig {
                    tag: "remote".to_string(),
                    protocol: DnsProtocol::Doh,
                    address: "1.1.1.1".to_string(),
                    port: None,
                    detour: Some("proxy".to_string()),
                },
                DnsServerConfig {
                    tag: "direct-doh".to_string(),
                    protocol: DnsProtocol::Doh,
                    address: "dns.google".to_string(),
                    port: None,
                    detour: Some("direct".to_string()),
                },
            ];

            let config = SingboxGenerator
                .generate(&[ss_node()], &[], &settings)
                .unwrap();

            assert_eq!(
                config["route"]["default_domain_resolver"],
                BOOTSTRAP_RESOLVER_TAG
            );
            let servers = config["dns"]["servers"].as_array().unwrap();
            if tun_enabled {
                assert!(
                    servers.iter().all(|s| s["type"] != "local"),
                    "no local resolver may be emitted under TUN"
                );
            }
            let bootstrap = servers
                .iter()
                .find(|s| s["tag"] == BOOTSTRAP_RESOLVER_TAG)
                .expect("bootstrap resolver must be emitted for the hostname-addressed server");
            assert_eq!(
                bootstrap["type"],
                if tun_enabled { "https" } else { "local" }
            );
            let direct = servers
                .iter()
                .find(|s| s["tag"] == "direct-doh")
                .expect("direct-doh server missing");
            assert_eq!(direct["domain_resolver"], BOOTSTRAP_RESOLVER_TAG);
        }
    }

    #[test]
    fn test_dns_tcp_server() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "dns-tcp".to_string(),
            protocol: DnsProtocol::Tcp,
            address: "8.8.8.8".to_string(),
            port: Some(5353),
            detour: None,
        }];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let servers = config["dns"]["servers"].as_array().unwrap();
        let tcp_server = servers.iter().find(|s| s["tag"] == "dns-tcp").unwrap();
        assert_eq!(tcp_server["type"], "tcp");
        assert_eq!(tcp_server["server"], "8.8.8.8");
        assert_eq!(tcp_server["server_port"], 5353);
    }

    #[test]
    fn test_dns_doh_server() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "dns-doh".to_string(),
            protocol: DnsProtocol::Doh,
            address: "cloudflare-dns.com".to_string(),
            port: None,
            detour: None,
        }];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let servers = config["dns"]["servers"].as_array().unwrap();
        let doh_server = servers.iter().find(|s| s["tag"] == "dns-doh").unwrap();
        assert_eq!(doh_server["type"], "https");
        assert_eq!(doh_server["server"], "cloudflare-dns.com");
        assert_eq!(doh_server["server_port"], 443);
        assert_eq!(doh_server["path"], "/dns-query");
    }

    #[test]
    fn test_dns_dot_server() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "dns-dot".to_string(),
            protocol: DnsProtocol::Dot,
            address: "dns.google".to_string(),
            port: None,
            detour: None,
        }];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let servers = config["dns"]["servers"].as_array().unwrap();
        let dot_server = servers.iter().find(|s| s["tag"] == "dns-dot").unwrap();
        assert_eq!(dot_server["type"], "tls");
        assert_eq!(dot_server["server"], "dns.google");
        assert_eq!(dot_server["server_port"], 853);
    }

    #[test]
    fn test_dns_doq_server() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "dns-doq".to_string(),
            protocol: DnsProtocol::Doq,
            address: "dns.adguard.com".to_string(),
            port: None,
            detour: None,
        }];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let servers = config["dns"]["servers"].as_array().unwrap();
        let doq_server = servers.iter().find(|s| s["tag"] == "dns-doq").unwrap();
        assert_eq!(doq_server["type"], "quic");
        assert_eq!(doq_server["server"], "dns.adguard.com");
        assert_eq!(doq_server["server_port"], 853);
    }

    #[test]
    fn test_dns_h3_server() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "dns-h3".to_string(),
            protocol: DnsProtocol::H3,
            address: "dns.google".to_string(),
            port: None,
            detour: None,
        }];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let servers = config["dns"]["servers"].as_array().unwrap();
        let h3_server = servers.iter().find(|s| s["tag"] == "dns-h3").unwrap();
        assert_eq!(h3_server["type"], "h3");
        assert_eq!(h3_server["server"], "dns.google");
        assert_eq!(h3_server["server_port"], 443);
    }

    #[test]
    fn test_dns_strategy_mapping() {
        let test_cases = [
            (DnsStrategy::PreferIpv4, "prefer_ipv4"),
            (DnsStrategy::PreferIpv6, "prefer_ipv6"),
            (DnsStrategy::Ipv4Only, "ipv4_only"),
            (DnsStrategy::Ipv6Only, "ipv6_only"),
        ];

        for (strategy, expected_str) in test_cases {
            let mut settings = default_settings();
            settings.dns.enabled = true;
            settings.dns.strategy = strategy;

            let generator = SingboxGenerator;
            let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

            assert_eq!(config["dns"]["strategy"], expected_str);
        }
    }

    #[test]
    fn test_singbox_tun_without_address_v6_resolves_ipv4_only() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.enabled = true;
        settings.dns.strategy = DnsStrategy::PreferIpv6;

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();
        assert_eq!(config["dns"]["strategy"], "ipv4_only");
    }

    #[test]
    fn test_singbox_tun_address_v6_keeps_configured_strategy() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.tun.address_v6 = Some("fd12::1/126".into());
        settings.dns.enabled = true;
        settings.dns.strategy = DnsStrategy::PreferIpv6;

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();
        assert_eq!(config["dns"]["strategy"], "prefer_ipv6");
    }

    #[test]
    fn test_dns_fakeip_config() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.fakeip = FakeIpConfig {
            enabled: true,
            inet4_range: "198.18.0.0/16".to_string(),
            inet6_range: "fc00::/16".to_string(),
        };

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        assert!(
            config["dns"].get("fakeip").is_none(),
            "legacy top-level dns.fakeip block deprecated in sing-box 1.12.0"
        );

        let servers = config["dns"]["servers"].as_array().unwrap();
        let fakeip_server = servers.iter().find(|s| s["tag"] == "fakeip").unwrap();
        assert_eq!(fakeip_server["type"], "fakeip");
        assert_eq!(fakeip_server["inet4_range"], "198.18.0.0/16");
        assert_eq!(fakeip_server["inet6_range"], "fc00::/16");

        assert_ne!(
            config["dns"]["final"], "fakeip",
            "a fakeip server cannot be the default resolver"
        );
        assert_eq!(config["dns"]["final"], settings.dns.servers[0].tag);

        let dns_rules = config["dns"]["rules"].as_array().unwrap();
        let fakeip_rule = dns_rules
            .iter()
            .find(|r| r["server"] == "fakeip")
            .expect("fakeip query_type rule not found");
        assert_eq!(fakeip_rule["query_type"], json!(["A", "AAAA"]));
    }

    #[test]
    fn test_dns_hosts_server() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.hosts = vec![
            HostOverride {
                domain: "example.com".to_string(),
                ip: "192.0.2.1".to_string(),
            },
            HostOverride {
                domain: "test.local".to_string(),
                ip: "192.0.2.2".to_string(),
            },
        ];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let servers = config["dns"]["servers"].as_array().unwrap();
        let hosts_server = servers.iter().find(|s| s["tag"] == "hosts").unwrap();

        assert_eq!(hosts_server["type"], "hosts");
        assert_eq!(
            hosts_server["predefined"]["example.com"],
            json!(["192.0.2.1"])
        );
        assert_eq!(
            hosts_server["predefined"]["test.local"],
            json!(["192.0.2.2"])
        );

        let dns_rules = config["dns"]["rules"].as_array().unwrap();
        assert_eq!(dns_rules[0]["server"], "hosts");
        assert_eq!(dns_rules[0]["domain"], json!(["example.com", "test.local"]));
    }

    #[test]
    fn test_dns_custom_rules() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.use_custom_rules = true;
        settings.dns.rules = vec![
            DnsRule {
                match_condition: DnsRuleMatch::GeoSite {
                    category: "cn".to_string(),
                },
                server_tag: "remote".to_string(),
            },
            DnsRule {
                match_condition: DnsRuleMatch::DomainSuffix {
                    suffix: ".google.com".to_string(),
                },
                server_tag: "domestic".to_string(),
            },
        ];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let rules = config["dns"]["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 2);

        assert_eq!(rules[0]["rule_set"], json!(["geosite-cn"]));
        assert_eq!(rules[0]["server"], "remote");

        assert_eq!(rules[1]["domain_suffix"], json!(["google.com"]));
        assert_eq!(rules[1]["server"], "domestic");
    }

    #[test]
    fn test_dns_disable_cache() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.disable_cache = true;

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        assert_eq!(config["dns"]["disable_cache"], true);
    }

    #[test]
    fn test_dns_client_subnet() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.client_subnet = Some("203.0.113.1".to_string());

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        assert_eq!(config["dns"]["client_subnet"], "203.0.113.1");
        let servers = config["dns"]["servers"].as_array().unwrap();
        for server in servers {
            assert!(server.get("client_subnet").is_none());
        }
    }

    #[test]
    fn derived_tun_dns_pins_unpinned_hostname_dial() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.enabled = false;

        let config = SingboxGenerator
            .generate(&[vless_node()], &[], &settings)
            .unwrap();

        assert_eq!(
            config["outbounds"][0]["domain_resolver"],
            BOOTSTRAP_RESOLVER_TAG
        );
        let servers = config["dns"]["servers"].as_array().unwrap();
        let bootstrap = servers
            .iter()
            .find(|s| s["tag"] == BOOTSTRAP_RESOLVER_TAG)
            .expect("bootstrap resolver missing from derived dns plane");
        assert!(bootstrap.get("detour").is_none());

        settings.dns.hosts = vec![HostOverride {
            domain: "example.com".into(),
            ip: "203.0.113.9".into(),
        }];
        let config = SingboxGenerator
            .generate(&[vless_node()], &[], &settings)
            .unwrap();

        assert_eq!(config["outbounds"][0]["domain_resolver"], "hosts");
    }

    #[test]
    fn test_derived_tun_dns_carries_disable_cache() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.enabled = false;
        settings.dns.disable_cache = true;

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        assert_eq!(config["dns"]["disable_cache"], true);
    }

    #[test]
    fn test_derived_tun_dns_carries_client_subnet() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.enabled = false;
        settings.dns.client_subnet = Some("203.0.113.1".to_string());
        settings.dns.hosts = vec![HostOverride {
            domain: "example.com".to_string(),
            ip: "93.184.216.34".to_string(),
        }];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        assert_eq!(config["dns"]["client_subnet"], "203.0.113.1");
        let servers = config["dns"]["servers"].as_array().unwrap();
        assert_eq!(servers.len(), 3);
        for server in servers {
            assert!(server.get("client_subnet").is_none());
        }
    }

    #[test]
    fn test_derived_tun_dns_without_cache_settings_emits_neither_key() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.enabled = false;

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        assert!(config["dns"].get("disable_cache").is_none());
        assert!(config["dns"].get("client_subnet").is_none());
        let servers = config["dns"]["servers"].as_array().unwrap();
        for server in servers {
            assert!(server.get("client_subnet").is_none());
        }
    }

    #[test]
    fn test_dns_server_detour_rejects_legacy_sentinel() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "proxy-dns".to_string(),
            protocol: DnsProtocol::Doh,
            address: "cloudflare-dns.com".to_string(),
            port: None,
            detour: Some("proxy-0".to_string()),
        }];

        let err = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap_err();
        assert!(matches!(
            err,
            ConfigError::InvalidDns(DnsValidationError::InvalidServerDetour { .. })
        ));
    }

    /// `detour: "direct"` names the empty direct outbound, which sing-box
    /// refuses to start against even though `sing-box check` accepts it. The
    /// server has to carry no detour at all.
    #[test]
    fn test_dns_server_direct_detour_is_not_emitted() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "direct-dns".to_string(),
            protocol: DnsProtocol::Udp,
            address: "223.5.5.5".to_string(),
            port: None,
            detour: Some("direct".to_string()),
        }];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let servers = config["dns"]["servers"].as_array().unwrap();
        let direct_dns = servers.iter().find(|s| s["tag"] == "direct-dns").unwrap();
        assert!(
            direct_dns.get("detour").is_none(),
            "a direct detour must not reach the config: {direct_dns}"
        );
    }

    #[test]
    fn test_derived_tun_dns_carries_the_host_pin() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.enabled = false;
        settings.dns.hosts = vec![HostOverride {
            domain: "ss.example.com".into(),
            ip: "203.0.113.9".into(),
        }];

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        let hosts = config["dns"]["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["tag"] == "hosts")
            .expect("the derived plane dropped the pin");
        assert_eq!(
            hosts["predefined"]["ss.example.com"],
            json!(["203.0.113.9"])
        );
        assert_eq!(config["dns"]["rules"][0]["server"], "hosts");
    }

    /// Dial-time resolution does not consult `dns.rules`, so the pin only
    /// reaches the proxy's own hostname when the outbound names it.
    #[test]
    fn test_pinned_node_resolves_through_the_hosts_server() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.hosts = vec![HostOverride {
            domain: "ss.example.com".into(),
            ip: "203.0.113.9".into(),
        }];

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        let proxy = &config["outbounds"][0];
        assert_eq!(proxy["domain_resolver"], "hosts");
        assert_ne!(
            config["route"]["default_domain_resolver"], "hosts",
            "the general resolver must not inherit the pin's NXDOMAIN on a miss"
        );
    }

    #[test]
    fn test_unpinned_node_gets_no_hosts_resolver() {
        let mut settings = default_settings();
        settings.tun.enabled = true;

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        assert_eq!(
            config["outbounds"][0]["domain_resolver"],
            BOOTSTRAP_RESOLVER_TAG
        );
    }

    /// Without a TUN or DNS section there is no `hosts` server to point at.
    #[test]
    fn test_hosts_resolver_is_not_named_when_no_dns_section_exists() {
        let mut settings = default_settings();
        settings.dns.enabled = false;
        settings.tun.enabled = false;
        settings.dns.hosts = vec![HostOverride {
            domain: "ss.example.com".into(),
            ip: "203.0.113.9".into(),
        }];

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        assert!(config.get("dns").is_none());
        assert!(config["outbounds"][0].get("domain_resolver").is_none());
    }

    #[test]
    fn test_dns_auto_derive_rules_from_routing() {
        let rules = vec![
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::GeoSite {
                    category: "google".to_string(),
                },
                action: RuleAction::Proxy,
                enabled: true,
                group: None,
                via_node: None,
            },
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::GeoSite {
                    category: "cn".to_string(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            },
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::Domain {
                    pattern: ".example.com".to_string(),
                },
                action: RuleAction::Proxy,
                enabled: true,
                group: None,
                via_node: None,
            },
        ];

        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.use_custom_rules = false;

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &rules, &settings).unwrap();

        let dns_rules = config["dns"]["rules"].as_array().unwrap();
        assert!(!dns_rules.is_empty());
    }

    #[test]
    fn test_dns_full_config_valid_json() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.strategy = DnsStrategy::Ipv6Only;
        settings.dns.servers = vec![
            DnsServerConfig {
                tag: "cloudflare".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: Some("proxy".to_string()),
            },
            DnsServerConfig {
                tag: "google".to_string(),
                protocol: DnsProtocol::Doq,
                address: "dns.adguard.com".to_string(),
                port: Some(784),
                detour: None,
            },
        ];
        settings.dns.use_custom_rules = true;
        settings.dns.rules = vec![
            DnsRule {
                match_condition: DnsRuleMatch::GeoSite {
                    category: "google".to_string(),
                },
                server_tag: "cloudflare".to_string(),
            },
            DnsRule {
                match_condition: DnsRuleMatch::DomainSuffix {
                    suffix: ".cn".to_string(),
                },
                server_tag: "google".to_string(),
            },
        ];
        settings.dns.fakeip = FakeIpConfig {
            enabled: true,
            inet4_range: "198.18.0.0/16".to_string(),
            inet6_range: "fc00::/16".to_string(),
        };
        settings.dns.disable_cache = true;
        settings.dns.client_subnet = Some("203.0.113.1".to_string());
        settings.dns.hosts = vec![
            HostOverride {
                domain: "example.com".to_string(),
                ip: "2001:db8::1".to_string(),
            },
            HostOverride {
                domain: "test.local".to_string(),
                ip: "fd00::1".to_string(),
            },
        ];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        assert!(config.get("dns").is_some());
        let dns = &config["dns"];

        assert_eq!(dns["strategy"], "ipv6_only");
        assert_eq!(dns["disable_cache"], true);

        let servers = dns["servers"].as_array().unwrap();
        assert!(servers.len() >= 3);

        let hosts_server = servers
            .iter()
            .find(|s| s["tag"] == "hosts")
            .expect("hosts server not found");
        assert_eq!(hosts_server["type"], "hosts");
        assert_eq!(
            hosts_server["predefined"]["example.com"],
            json!(["2001:db8::1"])
        );
        assert_eq!(hosts_server["predefined"]["test.local"], json!(["fd00::1"]));

        let fakeip_server = servers
            .iter()
            .find(|s| s["tag"] == "fakeip")
            .expect("fakeip server not found");
        assert_eq!(fakeip_server["type"], "fakeip");
        assert_eq!(fakeip_server["inet4_range"], "198.18.0.0/16");
        assert_eq!(fakeip_server["inet6_range"], "fc00::/16");
        assert!(dns.get("fakeip").is_none());
        assert_eq!(dns["final"], "cloudflare");

        assert_eq!(dns["client_subnet"], "203.0.113.1");

        let cloudflare = servers
            .iter()
            .find(|s| s["tag"] == "cloudflare")
            .expect("cloudflare server not found");
        assert!(cloudflare.get("client_subnet").is_none());
        assert_eq!(cloudflare["detour"], "proxy-0-Test SS");

        let google = servers
            .iter()
            .find(|s| s["tag"] == "google")
            .expect("google server not found");
        assert!(google.get("client_subnet").is_none());

        let dns_rules = dns["rules"].as_array().unwrap();
        assert_eq!(dns_rules.len(), 4);
        assert_eq!(dns_rules[0]["server"], "hosts");
        assert_eq!(dns_rules[3]["server"], "fakeip");
        assert_eq!(dns_rules[3]["query_type"], json!(["A", "AAAA"]));

        // Both configured servers are unusable for bootstrapping: "cloudflare"
        // detours through the proxy and "google" cannot resolve its own
        // hostname, so the generated local bootstrap resolver takes over.
        assert_eq!(
            config["route"]["default_domain_resolver"],
            BOOTSTRAP_RESOLVER_TAG
        );
        let bootstrap = servers
            .iter()
            .find(|s| s["tag"] == BOOTSTRAP_RESOLVER_TAG)
            .expect("bootstrap resolver missing from dns.servers");
        assert_eq!(bootstrap["type"], "local");
        assert_eq!(google["domain_resolver"], BOOTSTRAP_RESOLVER_TAG);

        let json_str = serde_json::to_string(&config).unwrap();
        let _: Value = serde_json::from_str(&json_str).unwrap();
    }

    #[test]
    fn test_singbox_tun_exclusion_process_name() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.tun.exclude_processes = vec!["cloudflared".to_string()];

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let rules = config["route"]["rules"].as_array().unwrap();
        let process_rule = rules
            .iter()
            .find(|r| r.get("process_name").is_some())
            .expect("process_name route rule not found");
        assert_eq!(process_rule["process_name"], json!(["cloudflared"]));
        assert_eq!(process_rule["outbound"], "direct");
    }

    #[test]
    fn test_singbox_tun_exclusion_domain() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.tun.exclude_domains = vec!["example.com".to_string(), "*.example.org".to_string()];
        settings.dns.enabled = true;

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let rules = config["route"]["rules"].as_array().unwrap();
        let domain_rule = rules
            .iter()
            .find(|r| r.get("domain_suffix").is_some())
            .expect("domain_suffix route rule not found");
        assert_eq!(
            domain_rule["domain_suffix"],
            json!(["example.com", "example.org"])
        );
        assert_eq!(domain_rule["outbound"], "direct");

        let dns_rules = config["dns"]["rules"].as_array().unwrap();
        let dns_first = dns_rules
            .iter()
            .find(|r| r.get("domain_suffix").is_some())
            .expect("domain_suffix DNS rule not found");
        assert_eq!(
            dns_first["domain_suffix"],
            json!(["example.com", "example.org"])
        );
    }

    #[test]
    fn test_singbox_derived_dns_wildcard_domains_stripped() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        let rules = vec![
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::Domain {
                    pattern: "*.google.com".into(),
                },
                action: RuleAction::Proxy,
                enabled: true,
                group: None,
                via_node: None,
            },
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::Domain {
                    pattern: "*.example.com".into(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            },
        ];

        let config = SingboxGenerator
            .generate(&[ss_node()], &rules, &settings)
            .unwrap();

        let dns_rules = config["dns"]["rules"].as_array().unwrap();
        let remote = dns_rules
            .iter()
            .find(|r| r["server"] == "remote")
            .expect("remote derived rule not found");
        assert!(
            remote["domain_suffix"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "google.com")
        );

        let domestic = dns_rules
            .iter()
            .find(|r| r["server"] == "domestic")
            .expect("domestic derived rule not found");
        assert_eq!(domestic["domain_suffix"], json!(["example.com"]));
    }

    #[test]
    fn test_singbox_no_emitted_domain_suffix_contains_wildcard() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.tun.enabled = true;
        settings.tun.exclude_domains = vec!["*.excluded.example".to_string()];
        settings.dns.rules = vec![DnsRule {
            match_condition: DnsRuleMatch::DomainSuffix {
                suffix: "*.google.com".to_string(),
            },
            server_tag: "remote".to_string(),
        }];
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::Domain {
                pattern: "*.wildcard.example".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let config = SingboxGenerator
            .generate(&[ss_node()], &rules, &settings)
            .unwrap();

        fn assert_no_wildcard(value: &Value) {
            match value {
                Value::Array(items) => {
                    for item in items {
                        assert!(
                            !item.as_str().unwrap_or("").contains('*'),
                            "wildcard leaked into emitted list: {item}"
                        );
                        assert_no_wildcard(item);
                    }
                }
                Value::Object(map) => {
                    for value in map.values() {
                        assert_no_wildcard(value);
                    }
                }
                _ => {}
            }
        }
        assert_no_wildcard(&config);
    }

    #[test]
    fn test_singbox_excluded_domains_use_the_direct_detoured_server() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.tun.exclude_domains = vec!["corp.example".to_string()];
        settings.dns.enabled = true;
        settings.dns.servers = vec![
            DnsServerConfig {
                tag: "remote".into(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".into(),
                port: None,
                detour: Some("proxy".into()),
            },
            DnsServerConfig {
                tag: "domestic".into(),
                protocol: DnsProtocol::Udp,
                address: "77.88.8.8".into(),
                port: None,
                detour: Some("direct".into()),
            },
        ];

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        let dns_rules = config["dns"]["rules"].as_array().unwrap();
        let rule = dns_rules
            .iter()
            .find(|r| r.get("domain_suffix").is_some())
            .expect("domain_suffix DNS rule not found");
        assert_eq!(rule["server"], "domestic");
    }

    #[test]
    fn test_singbox_tun_exclusion_dns_process() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.tun.exclude_processes = vec!["cloudflared".to_string()];
        settings.dns.enabled = true;

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let dns_rules = config["dns"]["rules"].as_array().unwrap();
        let proc_rule = dns_rules
            .iter()
            .find(|r| r.get("process_name").is_some())
            .expect("process_name DNS rule not found");
        assert_eq!(proc_rule["process_name"], json!(["cloudflared"]));
    }

    #[test]
    fn test_singbox_no_exclusion_when_tun_disabled() {
        let mut settings = default_settings();
        settings.tun.exclude_processes = vec!["cloudflared".to_string()];
        settings.tun.exclude_domains = vec!["example.com".to_string()];
        settings.dns.enabled = true;

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let rules = config["route"]["rules"].as_array().unwrap();
        for rule in rules {
            assert!(rule.get("process_name").is_none());
            assert!(rule.get("domain_suffix").is_none());
        }

        let dns_rules = config["dns"]["rules"].as_array().unwrap();
        for rule in dns_rules {
            assert!(rule.get("process_name").is_none());
        }
    }

    #[test]
    fn test_singbox_no_exclusion_when_lists_empty() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.enabled = true;

        let generator = SingboxGenerator;
        let config = generator.generate(&[ss_node()], &[], &settings).unwrap();

        let rules = config["route"]["rules"].as_array().unwrap();
        for rule in rules {
            assert!(rule.get("process_name").is_none());
            assert!(rule.get("domain_suffix").is_none());
        }
    }

    #[test]
    fn test_singbox_generation_flags_private_proxy_detoured_server() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "domestic".to_string(),
            protocol: DnsProtocol::Udp,
            address: "127.0.0.1".to_string(),
            port: None,
            detour: Some("proxy".to_string()),
        }];

        let node = ss_node();
        let first_proxy_tag = crate::config::common::outbound_tag(&node, 0);
        assert!(settings.dns.servers[0].resolves_via_proxy_private(BackendType::SingBox, false));

        let config = SingboxGenerator.generate(&[node], &[], &settings).unwrap();
        let server = config["dns"]["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["tag"] == "domestic")
            .expect("flagged server must survive generation");
        assert_eq!(server["detour"], first_proxy_tag);
    }

    #[test]
    fn test_singbox_derived_domestic_tag_missing_emits_no_domestic_rule() {
        let rules = vec![RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::GeoSite {
                category: "category-ru".to_string(),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.use_custom_rules = false;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "remote".to_string(),
            protocol: DnsProtocol::Doh,
            address: "1.1.1.1".to_string(),
            port: None,
            detour: None,
        }];

        let config = SingboxGenerator
            .generate(&[ss_node()], &rules, &settings)
            .unwrap();

        let servers = config["dns"]["servers"].as_array().unwrap();
        let tags: Vec<&str> = servers.iter().filter_map(|s| s["tag"].as_str()).collect();
        let rules = config["dns"]["rules"].as_array().unwrap();
        for rule in rules {
            if let Some(server) = rule["server"].as_str() {
                assert!(
                    tags.contains(&server),
                    "dns rule references missing server tag '{server}': {rule}"
                );
            }
        }
        assert!(
            rules.iter().all(|r| r["server"] != "domestic"),
            "domestic rule must not be emitted without a domestic server"
        );
    }

    #[test]
    fn test_singbox_custom_dns_geosite_registers_route_rule_set() {
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.use_custom_rules = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "remote".to_string(),
            protocol: DnsProtocol::Doh,
            address: "1.1.1.1".to_string(),
            port: None,
            detour: None,
        }];
        settings.dns.rules = vec![DnsRule {
            match_condition: DnsRuleMatch::GeoSite {
                category: "Google".to_string(),
            },
            server_tag: "remote".to_string(),
        }];

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();

        assert_eq!(
            config["dns"]["rules"][0]["rule_set"],
            json!(["geosite-google"])
        );
        let rule_sets = config["route"]["rule_set"].as_array().unwrap();
        assert!(
            rule_sets.iter().any(|r| r["tag"] == "geosite-google"),
            "route.rule_set must define the DNS GeoSite tag: {rule_sets:?}"
        );
    }

    #[test]
    fn test_singbox_auto_derived_dns_preserves_keyword_and_full_matchers() {
        let rules = vec![
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::DomainKeyword {
                    keyword: "yandex".to_string(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            },
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::DomainFull {
                    domain: "api.example.com".to_string(),
                },
                action: RuleAction::Proxy,
                enabled: true,
                group: None,
                via_node: None,
            },
        ];

        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.use_custom_rules = false;
        settings.dns.servers = vec![
            DnsServerConfig {
                tag: AUTO_SPLIT_REMOTE_TAG.to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            },
            DnsServerConfig {
                tag: AUTO_SPLIT_DOMESTIC_TAG.to_string(),
                protocol: DnsProtocol::Udp,
                address: "77.88.8.8".to_string(),
                port: None,
                detour: None,
            },
        ];

        let config = SingboxGenerator
            .generate(&[ss_node()], &rules, &settings)
            .unwrap();

        let dns_rules = config["dns"]["rules"].as_array().unwrap();
        let domestic = dns_rules
            .iter()
            .find(|r| r["domain_keyword"] == json!(["yandex"]))
            .expect("keyword matcher must stay domain_keyword");
        assert_eq!(domestic["server"], AUTO_SPLIT_DOMESTIC_TAG);
        let remote = dns_rules
            .iter()
            .find(|r| r["domain"] == json!(["api.example.com"]))
            .expect("full matcher must stay domain");
        assert_eq!(remote["server"], AUTO_SPLIT_REMOTE_TAG);
        assert!(
            dns_rules
                .iter()
                .all(|r| r["domain_suffix"] != json!(["yandex"])
                    && r["domain_suffix"] != json!(["api.example.com"]))
        );
    }

    #[test]
    fn test_singbox_derived_standard_tags_emit_both_split_rules() {
        let rules = vec![
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::GeoSite {
                    category: "google".to_string(),
                },
                action: RuleAction::Proxy,
                enabled: true,
                group: None,
                via_node: None,
            },
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::GeoSite {
                    category: "category-ru".to_string(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            },
        ];

        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.use_custom_rules = false;
        settings.dns.servers = vec![
            DnsServerConfig {
                tag: "remote".to_string(),
                protocol: DnsProtocol::Doh,
                address: "1.1.1.1".to_string(),
                port: None,
                detour: None,
            },
            DnsServerConfig {
                tag: "lan".to_string(),
                protocol: DnsProtocol::Udp,
                address: "223.5.5.5".to_string(),
                port: None,
                detour: None,
            },
        ];
        // The domestic split needs a `domestic` server to be legal.
        settings.dns.servers.push(DnsServerConfig {
            tag: AUTO_SPLIT_DOMESTIC_TAG.to_string(),
            protocol: DnsProtocol::Udp,
            address: "77.88.8.8".to_string(),
            port: None,
            detour: None,
        });

        let config = SingboxGenerator
            .generate(&[ss_node()], &rules, &settings)
            .unwrap();

        let dns_rules = config["dns"]["rules"].as_array().unwrap();
        let remote = dns_rules
            .iter()
            .find(|r| r["server"] == AUTO_SPLIT_REMOTE_TAG)
            .expect("remote split rule missing");
        let domestic = dns_rules
            .iter()
            .find(|r| r["server"] == AUTO_SPLIT_DOMESTIC_TAG)
            .expect("domestic split rule missing");
        assert_eq!(remote["rule_set"], json!(["geosite-google"]));
        assert_eq!(domestic["rule_set"], json!(["geosite-category-ru"]));
    }

    #[test]
    fn test_singbox_default_and_preset_servers_detour_remote_via_proxy_only() {
        for dns in [
            DnsConfig {
                enabled: true,
                ..DnsConfig::default()
            },
            {
                let mut d = DnsConfig::default();
                d.apply_dns_preset(&crate::models::builtin_dns_presets()[0]);
                d
            },
        ] {
            let mut settings = default_settings();
            settings.dns = dns;
            let config = SingboxGenerator
                .generate(&[ss_node()], &[], &settings)
                .unwrap();
            let servers = config["dns"]["servers"].as_array().unwrap();
            let remote = servers.iter().find(|s| s["tag"] == "remote").unwrap();
            let domestic = servers.iter().find(|s| s["tag"] == "domestic").unwrap();
            assert_eq!(remote["detour"], "proxy-0-Test SS");
            assert!(domestic.get("detour").is_none());
        }

        // Custom server with detour: None keeps existing direct/un-detoured behavior.
        let mut settings = default_settings();
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "custom".to_string(),
            protocol: DnsProtocol::Doh,
            address: "1.1.1.1".to_string(),
            port: None,
            detour: None,
        }];
        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();
        let custom = config["dns"]["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["tag"] == "custom")
            .unwrap();
        assert!(custom.get("detour").is_none());
    }

    #[test]
    fn test_singbox_dual_stack_hosts_dedup_domain_and_keep_both_families() {
        let mut settings = default_settings();
        settings.tun.enabled = true;
        settings.dns.strategy = DnsStrategy::PreferIpv4;
        // Dual-stack hosts output needs the configured PreferIpv4 in force: a
        // session without tun.address_v6 resolves IPv4 only.
        settings.tun.address_v6 = Some("fd12::1/126".into());
        settings.dns.hosts = vec![
            HostOverride {
                domain: "ss.example.com".into(),
                ip: "203.0.113.10".into(),
            },
            HostOverride {
                domain: "ss.example.com".into(),
                ip: "2001:db8::10".into(),
            },
            HostOverride {
                domain: "other.example.com".into(),
                ip: "198.51.100.1".into(),
            },
        ];

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &settings)
            .unwrap();
        let hosts_srv = config["dns"]["servers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["tag"] == "hosts")
            .unwrap();
        assert_eq!(
            hosts_srv["predefined"]["ss.example.com"],
            json!(["203.0.113.10", "2001:db8::10"])
        );
        assert_eq!(
            config["dns"]["rules"][0]["domain"],
            json!(["ss.example.com", "other.example.com"])
        );
        assert_eq!(config["outbounds"][0]["domain_resolver"], "hosts");
    }

    #[test]
    fn test_singbox_wrong_family_host_pin_omitted_under_single_family_strategy() {
        for (strategy, pin_ip) in [
            (DnsStrategy::Ipv4Only, "2001:db8::10"),
            (DnsStrategy::Ipv6Only, "203.0.113.10"),
        ] {
            let mut settings = default_settings();
            settings.tun.enabled = true;
            settings.dns.enabled = true;
            settings.dns.strategy = strategy;
            // The configured single-family policy must stay in force for this
            // test: a session without tun.address_v6 resolves IPv4 only.
            settings.tun.address_v6 = Some("fd12::1/126".into());
            settings.dns.hosts = vec![HostOverride {
                domain: "ss.example.com".into(),
                ip: pin_ip.into(),
            }];

            let config = SingboxGenerator
                .generate(&[ss_node()], &[], &settings)
                .unwrap();

            assert!(
                config["dns"]["servers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|s| s["tag"] != "hosts")
            );
            assert!(
                config["dns"]["rules"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|r| r["server"] != "hosts")
            );
            assert!(config["outbounds"][0].get("domain_resolver").is_none());
        }
    }

    #[test]
    fn vless_flow_utls_and_reality_defaults() {
        let unsupported = ProxyNode::Vless(VlessConfig {
            address: "a.example.com".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
            encryption: Some("none".into()),
            flow: Some("xtls-rprx-vision-udp443".into()),
            transport: TransportSettings::Tcp,
            tls: Some(crate::models::TlsSettings {
                server_name: Some("www.microsoft.com".into()),
                fingerprint: None,
                reality: true,
                public_key: Some("y4cM6qskQWOzeSG4ri9BPfEJm7ZJEXH8cUrRhse5nyI".into()),
                short_id: Some("6ba85179e30d4fc2".into()),
                ..Default::default()
            }),
            remark: Some("R".into()),
        });
        let ob = build_singbox_outbound(&unsupported, "p").unwrap();
        assert!(ob.get("flow").is_none());
        assert_eq!(
            ob["tls"]["utls"],
            json!({ "enabled": true, "fingerprint": "chrome" })
        );

        let vision = ProxyNode::Vless(VlessConfig {
            address: "b.example.com".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440001".into(),
            encryption: Some("none".into()),
            flow: Some("xtls-rprx-vision".into()),
            transport: TransportSettings::Tcp,
            tls: Some(crate::models::TlsSettings {
                fingerprint: Some("CHROME".into()),
                ..Default::default()
            }),
            remark: Some("V".into()),
        });
        let ob = build_singbox_outbound(&vision, "p").unwrap();
        assert_eq!(ob["flow"], "xtls-rprx-vision");
        assert_eq!(
            ob["tls"]["utls"],
            json!({ "enabled": true, "fingerprint": "chrome" })
        );
    }

    #[test]
    fn tun_exclusions_use_bootstrap_when_dns_off_or_proxy_only() {
        let mut derived = default_settings();
        derived.tun.enabled = true;
        derived.dns.enabled = false;
        derived.tun.exclude_domains = vec!["corp.example.com".into()];
        derived.tun.exclude_processes = vec!["cloudflared".into()];

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &derived)
            .unwrap();
        let rules = config["dns"]["rules"].as_array().unwrap();
        assert!(
            rules
                .iter()
                .any(|r| r["server"] == BOOTSTRAP_RESOLVER_TAG && r.get("process_name").is_some())
        );
        assert!(
            rules
                .iter()
                .any(|r| r["server"] == BOOTSTRAP_RESOLVER_TAG && r.get("domain_suffix").is_some())
        );

        let mut proxy_only = default_settings();
        proxy_only.tun.enabled = true;
        proxy_only.dns.enabled = true;
        proxy_only.dns.servers = vec![DnsServerConfig {
            tag: "remote".into(),
            protocol: DnsProtocol::Doh,
            address: "1.1.1.1".into(),
            port: None,
            detour: Some("proxy".into()),
        }];
        proxy_only.tun.exclude_domains = vec!["corp.example.com".into()];
        proxy_only.tun.exclude_processes = vec!["cloudflared".into()];

        let config = SingboxGenerator
            .generate(&[ss_node()], &[], &proxy_only)
            .unwrap();
        let rules = config["dns"]["rules"].as_array().unwrap();
        assert!(
            rules
                .iter()
                .any(|r| r["server"] == BOOTSTRAP_RESOLVER_TAG && r.get("process_name").is_some())
        );
        assert!(
            rules
                .iter()
                .any(|r| r["server"] == BOOTSTRAP_RESOLVER_TAG && r.get("domain_suffix").is_some())
        );
    }
}
