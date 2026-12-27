use std::io::Write;
use std::process::Command;

use serde_json::json;
use v2ray_rs_core::config::{
    ProbeConfigGenerator, XrayGenerator, XrayProbeGenerator, pick_free_loopback_ports, probe_tag,
};
use v2ray_rs_core::models::{
    AppSettings, BackendLogLevel, ConnectionNodeRef, DnsHijackMode, DnsProtocol, DnsRule,
    DnsRuleMatch, DnsServerConfig, HostOverride, ProxyNode, RoutingRule, RuleAction, RuleMatch,
    ShadowsocksConfig, SubscriptionNode, TlsSettings, TransportSettings, TrojanConfig, VlessConfig,
    VmessConfig, WsSettings,
};

fn xray_available() -> bool {
    let available = Command::new("xray")
        .arg("version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    assert!(
        available || std::env::var_os("V2RAY_RS_REQUIRE_BACKENDS").is_none(),
        "required backend xray is unavailable"
    );
    available
}

fn ss_node() -> ProxyNode {
    ProxyNode::Shadowsocks(ShadowsocksConfig {
        address: "ss.example.com".into(),
        port: 8388,
        method: "aes-256-gcm".into(),
        password: "secret".into(),
        remark: Some("Test SS".into()),
    })
}

fn check(name: &str, settings: &AppSettings) {
    check_with_rules(name, settings, &[]);
}

fn check_with_rules(name: &str, settings: &AppSettings, rules: &[RoutingRule]) {
    check_with_nodes(name, settings, rules, &[ss_node()]);
}

/// `xray run -test` starts the servers, so every case needs listen ports and a
/// TUN name of its own — otherwise it collides with a running instance of the
/// app, or with an earlier case, and fails for reasons that have nothing to do
/// with the config being checked.
fn isolate(name: &str, settings: &AppSettings) -> AppSettings {
    let slot: u16 = name
        .bytes()
        .fold(0u16, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u16))
        % 400;
    let mut isolated = settings.clone();
    isolated.socks_port = 39000 + slot;
    isolated.http_port = 39400 + slot;
    isolated.tun.interface_name = format!("xchk{slot}");
    isolated
}

fn check_with_nodes(
    name: &str,
    settings: &AppSettings,
    rules: &[RoutingRule],
    nodes: &[ProxyNode],
) -> serde_json::Value {
    let settings = &isolate(name, settings);
    let config = XrayGenerator
        .generate(nodes, rules, settings)
        .unwrap_or_else(|err| panic!("{name}: generate failed: {err}"));
    check_config(name, &config);
    config
}

fn check_config(name: &str, config: &serde_json::Value) {
    let json = serde_json::to_string_pretty(config).unwrap();

    let mut file = tempfile::Builder::new().suffix(".json").tempfile().unwrap();
    file.write_all(json.as_bytes()).unwrap();
    file.flush().unwrap();

    let output = Command::new("xray")
        .arg("run")
        .arg("-test")
        .arg("-c")
        .arg(file.path())
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "{name}: xray run -test failed\nstdout: {stdout}\nstderr: {stderr}\nconfig: {json}",
    );

    let deprecated: Vec<&str> = stdout
        .lines()
        .chain(stderr.lines())
        .filter(|line| line.to_ascii_lowercase().contains("deprecated"))
        .filter(|line| !deprecated_node_feature(line))
        .collect();
    assert!(
        deprecated.is_empty(),
        "{name}: xray reports deprecated settings\n{}\nconfig: {json}",
        deprecated.join("\n"),
    );
}

#[test]
fn generated_xray_configs_pass_xray_test() {
    if !xray_available() {
        eprintln!("xray not found in PATH, skipping");
        return;
    }

    let mut cases: Vec<(&str, AppSettings)> = Vec::new();

    cases.push(("plain", AppSettings::default()));
    for (name, tcp_keepalive_secs) in [("keepalive-custom", 45), ("keepalive-disabled", 0)] {
        cases.push((
            name,
            AppSettings {
                tcp_keepalive_secs,
                ..Default::default()
            },
        ));
    }

    let mut tun_only = AppSettings::default();
    tun_only.tun.enabled = true;
    cases.push(("tun-derived-dns-hijack", tun_only));

    let mut tun_native = AppSettings::default();
    tun_native.tun.enabled = true;
    tun_native.tun.dns_hijack = DnsHijackMode::Native;
    cases.push(("tun-derived-dns-native", tun_native));

    let mut tun_user_dns = AppSettings::default();
    tun_user_dns.tun.enabled = true;
    tun_user_dns.dns.enabled = true;
    tun_user_dns.dns.servers = vec![
        DnsServerConfig {
            tag: "remote".to_string(),
            protocol: DnsProtocol::Doh,
            address: "1.1.1.1".to_string(),
            port: None,
            detour: None,
        },
        DnsServerConfig {
            tag: "domestic".to_string(),
            protocol: DnsProtocol::Udp,
            address: "77.88.8.8".to_string(),
            port: None,
            detour: None,
        },
    ];
    cases.push(("tun-user-dns-hijack", tun_user_dns));

    let mut tun_pinned = AppSettings::default();
    tun_pinned.tun.enabled = true;
    tun_pinned.dns.hosts = vec![HostOverride {
        domain: "ss.example.com".to_string(),
        ip: "203.0.113.9".to_string(),
    }];
    cases.push(("tun-derived-dns-with-pinned-hosts", tun_pinned));

    let mut tun_direct_detour = AppSettings::default();
    tun_direct_detour.tun.enabled = true;
    tun_direct_detour.dns.enabled = true;
    tun_direct_detour.dns.servers = vec![
        DnsServerConfig {
            tag: "remote".to_string(),
            protocol: DnsProtocol::Doh,
            address: "dns.adguard.com".to_string(),
            port: None,
            detour: None,
        },
        DnsServerConfig {
            tag: "domestic".to_string(),
            protocol: DnsProtocol::Udp,
            address: "77.88.8.8".to_string(),
            port: None,
            detour: Some("direct".to_string()),
        },
    ];
    cases.push(("tun-user-dns-direct-detour", tun_direct_detour));

    let mut log_debug = AppSettings::default();
    log_debug.logging.backend_level = BackendLogLevel::Debug;
    log_debug.logging.connection_log = true;
    cases.push(("log-debug-connection-log", log_debug));

    for (name, settings) in &cases {
        check(name, settings);
    }
}

// Upstream deprecates these protocols; they come from the user's node, and a
// generator cannot remove them.
const DEPRECATED_NODE_FEATURES: &[&str] = &[
    "Shadowsocks",
    "VMess (with no Forward Secrecy, etc.)",
    "Trojan (with no Flow, etc.)",
    "WebSocket transport",
];

// Kept until upstream removes blackhole; Block rules need it for older xray.
const XRAY_BLACKHOLE_DEPRECATION: &str = "common/errors: This feature \"blackhole\" outbound is deprecated, will be removed soon and being migrated to \"freedom\" outbound with a blocking \"firewall\" rule.";

fn deprecated_node_feature(line: &str) -> bool {
    line.contains(XRAY_BLACKHOLE_DEPRECATION)
        || line.split_once("The feature ").is_some_and(|(_, rest)| {
            DEPRECATED_NODE_FEATURES.iter().any(|name| {
                rest.strip_prefix(name)
                    .is_some_and(|tail| tail.starts_with([' ', '(']))
            })
        })
}

fn reality_node() -> ProxyNode {
    ProxyNode::Vless(VlessConfig {
        address: "reality.example.com".into(),
        port: 443,
        uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
        encryption: Some("none".into()),
        flow: Some("xtls-rprx-vision".into()),
        transport: TransportSettings::Tcp,
        tls: Some(TlsSettings {
            server_name: Some("www.microsoft.com".into()),
            fingerprint: Some("chrome".into()),
            reality: true,
            public_key: Some("y4cM6qskQWOzeSG4ri9BPfEJm7ZJEXH8cUrRhse5nyI".into()),
            short_id: Some("6ba85179e30d4fc2".into()),
            ..Default::default()
        }),
        remark: Some("REALITY".into()),
    })
}

#[test]
fn tun_without_dns_and_hostname_reality_node_pass_xray_test() {
    if !xray_available() {
        eprintln!("xray not found in PATH, skipping");
        return;
    }

    let mut settings = AppSettings::default();
    settings.tun.enabled = true;
    settings.dns.enabled = false;
    settings.dns.hosts = vec![HostOverride {
        domain: "reality.example.com".to_string(),
        ip: "203.0.113.10".to_string(),
    }];

    check_with_nodes(
        "tun-no-dns-hostname-reality",
        &settings,
        &[],
        &[reality_node()],
    );
}

fn ws_node() -> ProxyNode {
    ProxyNode::Vless(VlessConfig {
        address: "ws.example.com".into(),
        port: 443,
        uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
        encryption: Some("none".into()),
        flow: None,
        transport: TransportSettings::Ws(WsSettings {
            path: "/ws".into(),
            host: Some("cdn.example.com".into()),
            headers: Default::default(),
        }),
        tls: Some(TlsSettings {
            server_name: Some("ws.example.com".into()),
            ..Default::default()
        }),
        remark: Some("Pinned WS".into()),
    })
}

fn ws_node_with_headers() -> ProxyNode {
    ProxyNode::Vless(VlessConfig {
        address: "ws-headers.example.com".into(),
        port: 443,
        uuid: "550e8400-e29b-41d4-a716-446655440001".into(),
        encryption: Some("none".into()),
        flow: None,
        transport: TransportSettings::Ws(WsSettings {
            path: "/ws".into(),
            host: Some("cdn.example.com".into()),
            headers: [("User-Agent".to_string(), "x".to_string())].into(),
        }),
        tls: Some(TlsSettings {
            server_name: Some("ws-headers.example.com".into()),
            ..Default::default()
        }),
        remark: Some("WS with headers".into()),
    })
}

#[test]
fn pinned_node_and_ws_transport_options_pass_xray_test() {
    if !xray_available() {
        eprintln!("xray not found in PATH, skipping");
        return;
    }

    let pinned = ConnectionNodeRef::Manual {
        node_id: uuid::Uuid::new_v4(),
    };
    let rules = vec![
        RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::Domain {
                pattern: "api.z.ai".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: Some(pinned),
        },
        RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::GeoIp {
                country_code: "RU".into(),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: None,
            via_node: None,
        },
    ];

    let settings = AppSettings {
        ws_heartbeat_secs: 30,
        ..Default::default()
    };

    check_with_nodes(
        "pinned-node-with-ws-heartbeat",
        &settings,
        &rules,
        &[ss_node(), ws_node(), ws_node_with_headers()],
    );
}

#[test]
fn new_rule_kinds_pass_xray_test() {
    if !xray_available() {
        eprintln!("xray not found in PATH, skipping");
        return;
    }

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
            match_condition: RuleMatch::DomainKeyword {
                keyword: "sina".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        },
        RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::DomainFull {
                domain: "ads.example.com".into(),
            },
            action: RuleAction::Block,
            enabled: true,
            group: None,
            via_node: None,
        },
        RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: RuleMatch::Protocol {
                name: "bittorrent".into(),
            },
            action: RuleAction::Block,
            enabled: true,
            group: None,
            via_node: None,
        },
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
            match_condition: RuleMatch::Network {
                spec: "tcp,udp".into(),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: None,
            via_node: None,
        },
    ];

    check_with_rules("new-rule-kinds", &AppSettings::default(), &rules);
}

#[test]
fn leading_dot_dns_suffix_generates_canonical_matcher() {
    if !xray_available() {
        eprintln!("xray not found in PATH, skipping");
        return;
    }

    let mut settings = AppSettings::default();
    settings.dns.enabled = true;
    settings.dns.use_custom_rules = true;
    settings.dns.servers = vec![DnsServerConfig {
        tag: "domestic".to_string(),
        protocol: DnsProtocol::Udp,
        address: "77.88.8.8".to_string(),
        port: None,
        detour: None,
    }];
    settings.dns.rules = vec![DnsRule {
        match_condition: DnsRuleMatch::DomainSuffix {
            suffix: ".ru".to_string(),
        },
        server_tag: "domestic".to_string(),
    }];

    let config = XrayGenerator
        .generate(&[ss_node()], &[], &settings)
        .unwrap_or_else(|err| panic!("leading-dot suffix: generate failed: {err}"));
    let json = serde_json::to_string(&config).unwrap();
    assert!(
        json.contains("\"domain:ru\""),
        "expected canonical domain:ru matcher\nconfig: {json}"
    );
    assert!(
        !json.contains("domain:.ru"),
        "leading dot leaked into matcher\nconfig: {json}"
    );

    check_with_nodes(
        "dns-custom-rules-leading-dot-suffix",
        &settings,
        &[],
        &[ss_node()],
    );
}

#[test]
fn udp_dns_servers_use_bare_host_and_optional_port() {
    if !xray_available() {
        eprintln!("xray not found in PATH, skipping");
        return;
    }

    let mut settings = AppSettings::default();
    settings.dns.enabled = true;
    settings.dns.servers = vec![
        DnsServerConfig {
            tag: "domestic".to_string(),
            protocol: DnsProtocol::Udp,
            address: "77.88.8.8".to_string(),
            port: None,
            detour: None,
        },
        DnsServerConfig {
            tag: "alt".to_string(),
            protocol: DnsProtocol::Udp,
            address: "8.8.8.8".to_string(),
            port: Some(5353),
            detour: None,
        },
    ];

    let config = XrayGenerator
        .generate(&[ss_node()], &[], &settings)
        .unwrap_or_else(|err| panic!("udp dns: generate failed: {err}"));
    let servers = config["dns"]["servers"].as_array().unwrap();
    assert!(
        servers
            .iter()
            .any(|s| s.as_str() == Some("77.88.8.8") || s["address"] == "77.88.8.8"),
        "default-port UDP entry must be a bare host without a port field: {servers:?}"
    );
    assert!(
        servers
            .iter()
            .any(|s| s["address"] == "8.8.8.8" && s["port"] == serde_json::json!(5353)),
        "non-default UDP port must ride the separate port field: {servers:?}"
    );
    let json = serde_json::to_string(&config).unwrap();
    assert!(
        !json.contains("udp://"),
        "xray 26.11.9 parses udp:// as a domain name\nconfig: {json}"
    );

    check_with_nodes("udp-dns-bare-host-endpoint", &settings, &[], &[ss_node()]);
}

fn vmess_node() -> ProxyNode {
    ProxyNode::Vmess(VmessConfig {
        address: "vmess.example.com".into(),
        port: 8443,
        uuid: "550e8400-e29b-41d4-a716-44665544000a".into(),
        alter_id: 0,
        security: "auto".into(),
        transport: TransportSettings::Tcp,
        tls: Some(TlsSettings::default()),
        remark: Some("VMess".into()),
    })
}

fn trojan_node() -> ProxyNode {
    ProxyNode::Trojan(TrojanConfig {
        address: "trojan.example.com".into(),
        port: 443,
        password: "trojan-pass".into(),
        transport: TransportSettings::Tcp,
        tls: Some(TlsSettings::default()),
        remark: Some("Trojan".into()),
    })
}

fn vless_node_with_flow(flow: &str) -> ProxyNode {
    ProxyNode::Vless(VlessConfig {
        address: "vless.example.com".into(),
        port: 443,
        uuid: "550e8400-e29b-41d4-a716-446655440002".into(),
        encryption: Some("none".into()),
        flow: Some(flow.into()),
        transport: TransportSettings::Tcp,
        tls: Some(TlsSettings {
            server_name: Some("vless.example.com".into()),
            ..Default::default()
        }),
        remark: Some("VLESS XTLS".into()),
    })
}

#[test]
fn flat_vmess_and_trojan_outbounds_pass_xray_test() {
    if !xray_available() {
        eprintln!("xray not found in PATH, skipping");
        return;
    }

    let config = check_with_nodes(
        "flat-vmess-trojan-outbounds",
        &AppSettings::default(),
        &[],
        &[vmess_node(), trojan_node()],
    );

    // Xray loads nested `settings.vnext` and `settings.servers` until 26.12.22,
    // so only the shape tells a flat config from a nested one on older binaries.
    let outbounds = config["outbounds"].as_array().unwrap();
    assert_eq!(
        outbounds[0]["settings"],
        json!({
            "address": "vmess.example.com",
            "port": 8443,
            "id": "550e8400-e29b-41d4-a716-44665544000a",
            "security": "auto",
        })
    );
    assert_eq!(
        outbounds[1]["settings"],
        json!({
            "address": "trojan.example.com",
            "port": 443,
            "password": "trojan-pass",
        })
    );
}

#[test]
fn legacy_vless_flow_is_dropped_and_passes_xray_test() {
    if !xray_available() {
        eprintln!("xray not found in PATH, skipping");
        return;
    }

    let nodes = [vless_node_with_flow("xtls-rprx-direct"), ss_node()];
    let config = check_with_nodes("legacy-vless-flow", &AppSettings::default(), &[], &nodes);

    let settings = &config["outbounds"][0]["settings"];
    assert!(
        settings.get("flow").is_none(),
        "xray rejects the legacy flow: {settings}"
    );
}

#[test]
fn flat_probe_outbounds_pass_xray_test() {
    if !xray_available() {
        eprintln!("xray not found in PATH, skipping");
        return;
    }

    let nodes = [
        vless_node_with_flow("xtls-rprx-direct"),
        vmess_node(),
        trojan_node(),
        ss_node(),
    ]
    .map(SubscriptionNode::new);
    let refs: Vec<&SubscriptionNode> = nodes.iter().collect();
    let mut ports = pick_free_loopback_ports(nodes.len() + 1).unwrap();
    let api_port = ports.remove(0);

    let config = XrayProbeGenerator.generate_with_secret(
        &refs,
        api_port,
        "https://cp.cloudflare.com/generate_204",
        4000,
        &ports,
        None,
    );

    // One Real Delay batch: a legacy flow on the first node must not take the
    // whole batch down.
    let expected = [
        json!({
            "address": "vless.example.com",
            "port": 443,
            "id": "550e8400-e29b-41d4-a716-446655440002",
            "encryption": "none",
        }),
        json!({
            "address": "vmess.example.com",
            "port": 8443,
            "id": "550e8400-e29b-41d4-a716-44665544000a",
            "security": "auto",
        }),
        json!({
            "address": "trojan.example.com",
            "port": 443,
            "password": "trojan-pass",
        }),
        json!({
            "address": "ss.example.com",
            "port": 8388,
            "method": "aes-256-gcm",
            "password": "secret",
        }),
    ];
    let outbounds = config["outbounds"].as_array().unwrap();
    assert_eq!(outbounds.len(), expected.len());
    for (i, settings) in expected.iter().enumerate() {
        assert_eq!(outbounds[i]["tag"], probe_tag(i));
        assert_eq!(outbounds[i]["settings"], *settings, "probe-{i}");
    }

    check_config("flat-probe-outbounds", &config);
}

#[test]
fn tun_without_dns_excludes_domains_directly() {
    if !xray_available() {
        eprintln!("xray not found in PATH, skipping");
        return;
    }

    let mut settings = AppSettings::default();
    settings.tun.enabled = true;
    settings.dns.enabled = false;
    settings.tun.exclude_domains = vec!["corp.example.com".to_string()];

    let config = check_with_nodes("tun-no-dns-exclude-domains", &settings, &[], &[ss_node()]);
    let servers = config["dns"]["servers"].as_array().unwrap();
    assert!(
        servers
            .iter()
            .any(|s| s["tag"] == "dns-direct" && s["domains"] == json!(["domain:corp.example.com"])),
        "expected dns-direct server for excluded domain: {servers:?}"
    );
}
