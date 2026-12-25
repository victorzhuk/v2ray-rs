use serde_json::Value;

use crate::config::v2ray::{V2rayFamilyBackend, generate_v2ray_family_config};
use crate::config::{ConfigError, ConfigGenerator, ResolvedNodeSet};
use crate::models::{
    AppSettings, BackendType, ProxyNode, RoutingRule, TransportSettings, VlessConfig,
};

pub struct XrayGenerator;

/// fwmark stamped on xray's own outbound sockets in TUN mode. The privileged
/// route helper installs a matching policy rule that diverts marked packets past
/// the TUN table, so `direct` traffic egresses the real interface instead of
/// looping back into the tunnel. Must match `XRAY_FWMARK` in the netctl crate.
pub const XRAY_TUN_FWMARK: u32 = 255;

impl XrayGenerator {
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

impl ConfigGenerator for XrayGenerator {
    fn generate(
        &self,
        nodes: &ResolvedNodeSet<'_>,
        rules: &[RoutingRule],
        settings: &AppSettings,
    ) -> Result<Value, ConfigError> {
        let nodes = nodes.to_vec();
        if let Some(node) = nodes.iter().find(|n| disables_tls_verification(n)) {
            return Err(ConfigError::UnsupportedTlsVerification {
                backend: BackendType::Xray,
                node: node.remark().unwrap_or(node.address()).to_string(),
            });
        }
        if let Some(node) = nodes.iter().find(|n| uses_legacy_h2(n)) {
            return Err(ConfigError::UnsupportedTransport {
                backend: BackendType::Xray,
                node: node.remark().unwrap_or(node.address()).to_string(),
            });
        }

        let mut config =
            generate_v2ray_family_config(&nodes, rules, settings, V2rayFamilyBackend::Xray);

        patch_xray_outbounds(&mut config, &nodes, settings);

        if settings.tun.enabled {
            apply_tun_fwmark(&mut config);
            apply_tun_domain_strategy(&mut config, tun_domain_strategy(settings));
        }

        Ok(config)
    }
}

/// Xray removed the legacy HTTP/2 transport; V2Fly and sing-box still emit it.
pub(crate) fn uses_legacy_h2(node: &ProxyNode) -> bool {
    let transport = match node {
        ProxyNode::Vless(c) => &c.transport,
        ProxyNode::Vmess(c) => &c.transport,
        ProxyNode::Trojan(c) => &c.transport,
        ProxyNode::Shadowsocks(_) => return false,
    };
    matches!(transport, TransportSettings::H2(_))
}

/// xray 26.6.22+ removed `allowInsecure` with no drop-in replacement, so a node
/// that opts out of verification cannot be expressed. Failing beats emitting a
/// config that silently verifies what the user asked not to. REALITY has no
/// such knob and is unaffected.
fn disables_tls_verification(node: &ProxyNode) -> bool {
    let tls = match node {
        ProxyNode::Vless(c) => c.tls.as_ref(),
        ProxyNode::Vmess(c) => c.tls.as_ref(),
        ProxyNode::Trojan(c) => c.tls.as_ref(),
        ProxyNode::Shadowsocks(_) => None,
    };
    tls.is_some_and(|t| !t.reality && !t.verify)
}

/// Stamps every dialing outbound with the TUN fwmark via `streamSettings.sockopt.mark`
/// so the route helper's policy rules exempt xray's own traffic from the tunnel.
/// The blackhole `block` and internal-resolver `dns` outbounds never dial, so
/// they are skipped.
fn apply_tun_fwmark(config: &mut Value) {
    let Some(outbounds) = config["outbounds"].as_array_mut() else {
        return;
    };
    for outbound in outbounds {
        if outbound["protocol"] == "blackhole" || outbound["protocol"] == "dns" {
            continue;
        }
        outbound["streamSettings"]["sockopt"]["mark"] = Value::from(XRAY_TUN_FWMARK);
    }
}

/// Routes the dialer's own hostname lookups through xray's built-in resolver
/// instead of the OS one.
///
/// The default `AsIs` hands a proxy server's hostname to Go's resolver, which
/// reads `/etc/resolv.conf` and queries on an unmarked socket — a socket the TUN
/// captures, so the lookup needed to build the tunnel is sent through it. Paired
/// with pinned `dns.hosts` entries the built-in resolver answers locally and the
/// loop never forms; xray's own docs recommend exactly this pinning for
/// transparent-proxy setups.
fn apply_tun_domain_strategy(config: &mut Value, strategy: &str) {
    let Some(outbounds) = config["outbounds"].as_array_mut() else {
        return;
    };
    for outbound in outbounds {
        if outbound["protocol"] == "blackhole" || outbound["protocol"] == "dns" {
            continue;
        }
        outbound["streamSettings"]["sockopt"]["domainStrategy"] = Value::from(strategy);
    }
}

fn patch_xray_outbounds(config: &mut Value, nodes: &[ProxyNode], settings: &AppSettings) {
    let Some(outbounds) = config["outbounds"].as_array_mut() else {
        return;
    };

    for (i, node) in nodes.iter().enumerate() {
        let Some(outbound) = outbounds.get_mut(i) else {
            continue;
        };
        if let ProxyNode::Vless(c) = node {
            apply_xray_vless_extensions(outbound, c);
        }
        migrate_ws_host(outbound);
        apply_ws_heartbeat(outbound, settings.ws_heartbeat_secs);
    }
}

fn apply_ws_heartbeat(outbound: &mut Value, secs: u32) {
    if secs == 0 {
        return;
    }
    let Some(ws) = outbound
        .get_mut("streamSettings")
        .and_then(|s| s.get_mut("wsSettings"))
        .and_then(|w| w.as_object_mut())
    else {
        return;
    };
    ws.insert("heartbeatPeriod".to_string(), Value::from(secs));
}

/// Builds a single xray outbound (v2ray-family outbound plus xray-specific
/// XTLS flow extensions) for the given node and tag. Shared with the Real Delay
/// probe config generator.
pub(crate) fn build_xray_outbound(node: &ProxyNode, tag: &str) -> Value {
    let mut outbound =
        crate::config::v2ray::build_family_outbound(node, tag, V2rayFamilyBackend::Xray);
    if let ProxyNode::Vless(c) = node {
        apply_xray_vless_extensions(&mut outbound, c);
    }
    migrate_ws_host(&mut outbound);
    outbound
}

/// xray 26 warns on every start that `wsSettings.headers.Host` is deprecated and
/// due for removal in favour of a dedicated `host` field, which also outranks the
/// header when both are present. Move it across so the config outlives the removal.
fn migrate_ws_host(outbound: &mut Value) {
    let Some(ws) = outbound
        .get_mut("streamSettings")
        .and_then(|s| s.get_mut("wsSettings"))
        .and_then(|w| w.as_object_mut())
    else {
        return;
    };
    let Some(headers) = ws.get_mut("headers").and_then(|h| h.as_object_mut()) else {
        return;
    };
    let Some(key) = headers
        .keys()
        .find(|k| k.eq_ignore_ascii_case("host"))
        .cloned()
    else {
        return;
    };
    let Some(host) = headers.remove(&key) else {
        return;
    };
    if headers.is_empty() {
        ws.remove("headers");
    }
    ws.insert("host".to_string(), host);
}

fn apply_xray_vless_extensions(outbound: &mut Value, c: &VlessConfig) {
    if let Some(flow) = &c.flow
        && is_xtls_flow(flow)
    {
        outbound["settings"]["flow"] = serde_json::json!(flow);
    }
}

/// `Use*` rather than `Force*`: a node whose address family the resolver cannot
/// satisfy should still be dialled as-is instead of failing the connection.
fn tun_domain_strategy(settings: &AppSettings) -> &'static str {
    match settings.effective_dns_strategy() {
        crate::models::DnsStrategy::Ipv6Only | crate::models::DnsStrategy::PreferIpv6 => "UseIPv6",
        _ => "UseIPv4",
    }
}

/// Xray accepts only these two flows; a legacy one such as `xtls-rprx-direct`
/// makes it reject the whole config.
fn is_xtls_flow(flow: &str) -> bool {
    matches!(flow, "xtls-rprx-vision" | "xtls-rprx-vision-udp443")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::*;
    use uuid::Uuid;

    fn xray_vless_with_xtls() -> ProxyNode {
        ProxyNode::Vless(VlessConfig {
            address: "xray.example.com".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440007".into(),
            encryption: Some("none".into()),
            flow: Some("xtls-rprx-vision".into()),
            transport: TransportSettings::Tcp,
            tls: Some(TlsSettings {
                server_name: Some("xray.example.com".into()),
                fingerprint: Some("chrome".into()),
                ..Default::default()
            }),
            remark: Some("XTLS Node".into()),
        })
    }

    fn ws_vless_with_host_header(headers: &[(&str, &str)]) -> ProxyNode {
        ProxyNode::Vless(VlessConfig {
            address: "ws.example.com".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440008".into(),
            encryption: Some("none".into()),
            flow: None,
            transport: TransportSettings::Ws(WsSettings {
                path: "/ws".into(),
                host: Some("cdn.example.com".into()),
                headers: headers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            }),
            tls: Some(TlsSettings {
                server_name: Some("ws.example.com".into()),
                ..Default::default()
            }),
            remark: Some("WS Node".into()),
        })
    }

    #[test]
    fn xray_log_defaults_silence_access() {
        let node = ws_vless_with_host_header(&[]);
        let config = XrayGenerator
            .generate(&[node], &[], &AppSettings::default())
            .unwrap();

        assert_eq!(
            config["log"],
            serde_json::json!({ "loglevel": "warning", "access": "none" })
        );
    }

    #[test]
    fn test_ws_host_header_moves_to_dedicated_field() {
        let node = ws_vless_with_host_header(&[]);
        let config = XrayGenerator
            .generate(&[node], &[], &AppSettings::default())
            .unwrap();

        let ws = &config["outbounds"][0]["streamSettings"]["wsSettings"];
        assert_eq!(ws["host"], "cdn.example.com");
        assert!(
            ws.get("headers").is_none(),
            "Host was the only header, so headers should be gone: {ws}"
        );
    }

    #[test]
    fn test_ws_host_migration_keeps_other_headers() {
        let node = ws_vless_with_host_header(&[("Host", "cdn.example.com"), ("X-Tag", "keep")]);
        let config = XrayGenerator
            .generate(&[node], &[], &AppSettings::default())
            .unwrap();

        let ws = &config["outbounds"][0]["streamSettings"]["wsSettings"];
        assert_eq!(ws["host"], "cdn.example.com");
        assert_eq!(ws["headers"]["X-Tag"], "keep");
        assert!(ws["headers"].get("Host").is_none());
    }

    #[test]
    fn test_ws_host_with_custom_headers_moves_to_dedicated_field() {
        let node = ws_vless_with_host_header(&[("User-Agent", "x")]);
        let config = XrayGenerator
            .generate(&[node], &[], &AppSettings::default())
            .unwrap();

        let ws = &config["outbounds"][0]["streamSettings"]["wsSettings"];
        assert_eq!(ws["host"], "cdn.example.com");
        let headers = ws["headers"].as_object().unwrap();
        assert_eq!(headers.len(), 1, "{ws}");
        assert_eq!(headers["User-Agent"], "x");
    }

    #[test]
    fn test_ws_lowercase_host_header_wins_over_node_host() {
        let node = ws_vless_with_host_header(&[("host", "front.example.com")]);
        let config = XrayGenerator
            .generate(&[node], &[], &AppSettings::default())
            .unwrap();

        let ws = &config["outbounds"][0]["streamSettings"]["wsSettings"];
        assert_eq!(ws["host"], "front.example.com");
        assert!(ws.get("headers").is_none(), "{ws}");
    }

    #[test]
    fn test_tun_sets_domain_strategy_so_the_dialer_uses_the_builtin_resolver() {
        let settings = AppSettings {
            tun: TunConfig {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };

        let config = XrayGenerator
            .generate(&[ws_vless_with_host_header(&[])], &[], &settings)
            .unwrap();

        for outbound in config["outbounds"].as_array().unwrap() {
            let sockopt = &outbound["streamSettings"]["sockopt"];
            if outbound["protocol"] == "blackhole" || outbound["protocol"] == "dns" {
                assert!(sockopt.get("domainStrategy").is_none());
            } else {
                assert_eq!(
                    sockopt["domainStrategy"], "UseIPv4",
                    "dialer must not fall back to the OS resolver under TUN: {outbound}"
                );
            }
        }
    }

    #[test]
    fn test_no_domain_strategy_without_tun() {
        let config = XrayGenerator
            .generate(
                &[ws_vless_with_host_header(&[])],
                &[],
                &AppSettings::default(),
            )
            .unwrap();

        assert!(
            config["outbounds"][0]["streamSettings"]["sockopt"]
                .get("domainStrategy")
                .is_none()
        );
    }

    #[test]
    fn test_ws_heartbeat_emitted_when_configured() {
        let settings = AppSettings {
            ws_heartbeat_secs: 30,
            ..Default::default()
        };

        let config = XrayGenerator
            .generate(&[ws_vless_with_host_header(&[])], &[], &settings)
            .unwrap();

        assert_eq!(
            config["outbounds"][0]["streamSettings"]["wsSettings"]["heartbeatPeriod"],
            30
        );
    }

    #[test]
    fn test_ws_heartbeat_absent_by_default() {
        let config = XrayGenerator
            .generate(
                &[ws_vless_with_host_header(&[])],
                &[],
                &AppSettings::default(),
            )
            .unwrap();

        assert!(
            config["outbounds"][0]["streamSettings"]["wsSettings"]
                .get("heartbeatPeriod")
                .is_none()
        );
    }

    #[test]
    fn test_non_ws_outbound_untouched_by_host_migration() {
        let config = XrayGenerator
            .generate(&[xray_vless_with_xtls()], &[], &AppSettings::default())
            .unwrap();

        let stream = &config["outbounds"][0]["streamSettings"];
        assert_eq!(stream["network"], "tcp");
        assert!(stream.get("wsSettings").is_none());
    }

    fn vless_without_xtls() -> ProxyNode {
        ProxyNode::Vless(VlessConfig {
            address: "plain.example.com".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440009".into(),
            encryption: Some("none".into()),
            flow: None,
            transport: TransportSettings::Ws(WsSettings {
                path: "/ws".into(),
                host: None,
                headers: Default::default(),
            }),
            tls: Some(TlsSettings {
                server_name: Some("plain.example.com".into()),
                ..Default::default()
            }),
            remark: Some("Plain VLESS".into()),
        })
    }

    #[test]
    fn test_xray_xtls_flow_applied() {
        let generator = XrayGenerator;
        let config = generator
            .generate(&[xray_vless_with_xtls()], &[], &AppSettings::default())
            .unwrap();

        let outbound = &config["outbounds"][0];
        assert_eq!(outbound["settings"]["flow"], "xtls-rprx-vision");
        assert!(outbound["settings"].get("vnext").is_none(), "{outbound}");
        assert_eq!(outbound["streamSettings"]["security"], "tls");
    }

    #[test]
    fn test_xray_flat_outbound_settings_for_all_protocols() {
        let nodes = vec![
            xray_vless_with_xtls(),
            ProxyNode::Vmess(VmessConfig {
                address: "vmess.example.com".into(),
                port: 8443,
                uuid: "550e8400-e29b-41d4-a716-44665544000a".into(),
                alter_id: 0,
                security: "auto".into(),
                transport: TransportSettings::Tcp,
                tls: Some(TlsSettings::default()),
                remark: Some("VMess".into()),
            }),
            ProxyNode::Trojan(TrojanConfig {
                address: "trojan.example.com".into(),
                port: 443,
                password: "trojan-pass".into(),
                transport: TransportSettings::Tcp,
                tls: Some(TlsSettings::default()),
                remark: Some("Trojan".into()),
            }),
            ProxyNode::Shadowsocks(ShadowsocksConfig {
                address: "ss.example.com".into(),
                port: 8388,
                method: "aes-256-gcm".into(),
                password: "ss-pass".into(),
                remark: Some("SS".into()),
            }),
        ];

        let config = XrayGenerator
            .generate(&nodes, &[], &AppSettings::default())
            .unwrap();
        let outbounds = config["outbounds"].as_array().unwrap();

        let vless = &outbounds[0]["settings"];
        assert_eq!(
            vless,
            &serde_json::json!({
                "address": "xray.example.com",
                "port": 443,
                "id": "550e8400-e29b-41d4-a716-446655440007",
                "encryption": "none",
                "flow": "xtls-rprx-vision",
            })
        );
        assert_eq!(outbounds[0]["streamSettings"]["security"], "tls");

        let vmess = &outbounds[1]["settings"];
        assert_eq!(
            vmess,
            &serde_json::json!({
                "address": "vmess.example.com",
                "port": 8443,
                "id": "550e8400-e29b-41d4-a716-44665544000a",
                "security": "auto",
            })
        );
        assert_eq!(outbounds[1]["protocol"], "vmess");

        let trojan = &outbounds[2]["settings"];
        assert_eq!(
            trojan,
            &serde_json::json!({
                "address": "trojan.example.com",
                "port": 443,
                "password": "trojan-pass",
            })
        );
        assert_eq!(outbounds[2]["protocol"], "trojan");

        let ss = &outbounds[3]["settings"];
        assert_eq!(
            ss,
            &serde_json::json!({
                "address": "ss.example.com",
                "port": 8388,
                "method": "aes-256-gcm",
                "password": "ss-pass",
            })
        );
        assert_eq!(outbounds[3]["protocol"], "shadowsocks");
    }

    #[test]
    fn test_xray_drops_non_xtls_flow_and_keeps_flat_settings() {
        let ProxyNode::Vless(mut cfg) = xray_vless_with_xtls() else {
            unreachable!()
        };
        cfg.flow = Some("not-an-xtls-flow".into());
        let outbound = build_xray_outbound(&ProxyNode::Vless(cfg), "probe-0");

        assert_eq!(outbound["settings"]["address"], "xray.example.com");
        assert_eq!(outbound["settings"]["port"], 443);
        assert_eq!(
            outbound["settings"]["id"],
            "550e8400-e29b-41d4-a716-446655440007"
        );
        assert_eq!(outbound["settings"]["encryption"], "none");
        assert!(outbound["settings"].get("flow").is_none(), "{outbound}");
        assert!(outbound["settings"].get("vnext").is_none(), "{outbound}");
    }

    #[test]
    fn test_xray_emits_only_supported_vless_flows() {
        for (flow, emitted) in [
            ("xtls-rprx-vision", Some("xtls-rprx-vision")),
            ("xtls-rprx-vision-udp443", Some("xtls-rprx-vision-udp443")),
            ("xtls-rprx-direct", None),
            ("xtls-rprx-origin", None),
            ("xtls-rprx-splice", None),
        ] {
            let ProxyNode::Vless(mut cfg) = xray_vless_with_xtls() else {
                unreachable!()
            };
            cfg.flow = Some(flow.into());
            let node = ProxyNode::Vless(cfg);

            let probed = build_xray_outbound(&node, "probe-0");
            assert_eq!(
                probed["settings"].get("flow").and_then(Value::as_str),
                emitted,
                "probe outbound for flow {flow}: {probed}"
            );

            let config = XrayGenerator
                .generate(std::slice::from_ref(&node), &[], &AppSettings::default())
                .unwrap();
            assert_eq!(
                config["outbounds"][0]["settings"]
                    .get("flow")
                    .and_then(Value::as_str),
                emitted,
                "outbound for flow {flow}"
            );
        }
    }

    #[test]
    fn test_xray_domain_wildcard_emitted_as_domain_suffix() {
        let rules = vec![RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::Domain {
                pattern: "*.google.com".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: None,
        }];

        let config = XrayGenerator
            .generate(&[xray_vless_with_xtls()], &rules, &AppSettings::default())
            .unwrap();

        let routing_rules = config["routing"]["rules"].as_array().unwrap();
        assert_eq!(routing_rules[0]["domain"][0], "domain:google.com");
    }

    #[test]
    fn test_xray_verify_on_omits_allow_insecure() {
        let config = XrayGenerator
            .generate(&[xray_vless_with_xtls()], &[], &AppSettings::default())
            .unwrap();

        let tls = &config["outbounds"][0]["streamSettings"]["tlsSettings"];
        assert!(tls.is_object());
        assert!(tls.get("allowInsecure").is_none(), "{tls}");
    }

    fn insecure_trojan(reality: bool) -> ProxyNode {
        ProxyNode::Trojan(TrojanConfig {
            address: "insecure.example.com".into(),
            port: 443,
            password: "trojan-pass".into(),
            transport: TransportSettings::Tcp,
            tls: Some(TlsSettings {
                server_name: Some("insecure.example.com".into()),
                verify: false,
                reality,
                public_key: reality.then(|| "pbk".into()),
                ..Default::default()
            }),
            remark: Some("Insecure Node".into()),
        })
    }

    #[test]
    fn test_xray_rejects_disabled_tls_verification() {
        let err = XrayGenerator
            .generate(
                &[xray_vless_with_xtls(), insecure_trojan(false)],
                &[],
                &AppSettings::default(),
            )
            .unwrap_err();

        match &err {
            ConfigError::UnsupportedTlsVerification { backend, node } => {
                assert_eq!(*backend, BackendType::Xray);
                assert_eq!(node, "Insecure Node");
            }
            other => panic!("expected UnsupportedTlsVerification, got {other:?}"),
        }
        assert_eq!(
            err.to_string(),
            "node 'Insecure Node' disables certificate verification, which backend xray does not \
             support; enable verification or use sing-box"
        );
    }

    #[test]
    fn test_write_config_rejects_disabled_tls_verification_for_xray() {
        let dir = tempfile::TempDir::new().unwrap();
        let writer = crate::config::ConfigWriter::with_dir(dir.path().to_path_buf());
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::Xray;

        let result = writer.write_config(
            &ResolvedNodeSet::from_nodes(&[insecure_trojan(false)]).unwrap(),
            &[],
            &settings,
            &[],
        );

        assert!(matches!(
            result,
            Err(ConfigError::UnsupportedTlsVerification { .. })
        ));
        assert!(!writer.output_path(BackendType::Xray).exists());
    }

    #[test]
    fn test_xray_reality_ignores_verify_flag() {
        let config = XrayGenerator
            .generate(&[insecure_trojan(true)], &[], &AppSettings::default())
            .unwrap();

        assert_eq!(
            config["outbounds"][0]["streamSettings"]["security"],
            "reality"
        );
    }

    #[test]
    fn test_xray_non_xtls_unmodified() {
        let generator = XrayGenerator;
        let config = generator
            .generate(&[vless_without_xtls()], &[], &AppSettings::default())
            .unwrap();

        let outbound = &config["outbounds"][0];
        assert_eq!(outbound["streamSettings"]["security"], "tls");
    }

    #[test]
    fn test_xray_dns_downgrades_dot_doq_and_h3_to_doh() {
        let generator = XrayGenerator;
        let mut settings = AppSettings::default();
        settings.dns.enabled = true;
        settings.dns.servers = vec![
            DnsServerConfig {
                tag: "dot".into(),
                protocol: DnsProtocol::Dot,
                address: "dns.google".into(),
                port: None,
                detour: None,
            },
            DnsServerConfig {
                tag: "doq".into(),
                protocol: DnsProtocol::Doq,
                address: "dns.adguard.com".into(),
                port: None,
                detour: None,
            },
            DnsServerConfig {
                tag: "h3".into(),
                protocol: DnsProtocol::H3,
                address: "cloudflare-dns.com".into(),
                port: None,
                detour: None,
            },
        ];

        let config = generator
            .generate(&[vless_without_xtls()], &[], &settings)
            .unwrap();

        let servers = config["dns"]["servers"].as_array().unwrap();
        assert_eq!(servers[0].as_str(), Some("https://dns.google/dns-query"));
        assert_eq!(
            servers[1].as_str(),
            Some("https://dns.adguard.com/dns-query")
        );
        assert_eq!(
            servers[2].as_str(),
            Some("https://cloudflare-dns.com/dns-query")
        );
    }

    #[test]
    fn test_xray_mixed_nodes() {
        let generator = XrayGenerator;
        let nodes = vec![
            xray_vless_with_xtls(),
            vless_without_xtls(),
            ProxyNode::Shadowsocks(ShadowsocksConfig {
                address: "ss.example.com".into(),
                port: 8388,
                method: "aes-256-gcm".into(),
                password: "secret".into(),
                remark: Some("SS".into()),
            }),
        ];

        let config = generator
            .generate(&nodes, &[], &AppSettings::default())
            .unwrap();

        let outbounds = config["outbounds"].as_array().unwrap();
        assert_eq!(outbounds.len(), 5);

        assert_eq!(outbounds[0]["streamSettings"]["security"], "tls");
        assert_eq!(outbounds[1]["streamSettings"]["security"], "tls");
        assert_eq!(outbounds[2]["protocol"], "shadowsocks");
    }

    #[test]
    fn test_xray_error_on_empty_nodes() {
        let generator = XrayGenerator;
        let result = generator.generate(&[], &[], &AppSettings::default());
        assert!(result.is_err());
    }

    #[test]
    fn test_xray_generator_emits_tun_inbound_when_enabled() {
        let mut settings = AppSettings::default();
        settings.tun.enabled = true;

        let config = XrayGenerator
            .generate(&[xray_vless_with_xtls()], &[], &settings)
            .unwrap();

        let tun = config["inbounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["protocol"] == "tun")
            .expect("xray tun inbound missing");
        assert!(tun["settings"].get("autoOutboundsInterface").is_none());
        assert_eq!(tun["sniffing"]["enabled"], true);
    }

    #[test]
    fn test_xray_tun_marks_dialing_outbounds() {
        let mut settings = AppSettings::default();
        settings.tun.enabled = true;

        let config = XrayGenerator
            .generate(&[xray_vless_with_xtls()], &[], &settings)
            .unwrap();

        for outbound in config["outbounds"].as_array().unwrap() {
            if outbound["protocol"] == "blackhole" || outbound["protocol"] == "dns" {
                assert!(outbound["streamSettings"]["sockopt"]["mark"].is_null());
            } else {
                assert_eq!(outbound["streamSettings"]["sockopt"]["mark"], 255);
            }
        }
    }

    #[test]
    fn test_xray_tun_marks_every_dialing_outbound() {
        let mut settings = AppSettings::default();
        settings.tun.enabled = true;
        let nodes = [xray_vless_with_xtls(), ws_vless_with_host_header(&[])];
        let rules = vec![RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::Domain {
                pattern: "api.example.com".into(),
            },
            action: RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node: Some(ConnectionNodeRef::Manual {
                node_id: Uuid::new_v4(),
            }),
        }];

        let config = XrayGenerator.generate(&nodes, &rules, &settings).unwrap();

        let via_rule = config["routing"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| {
                r["domain"]
                    .as_array()
                    .is_some_and(|d| d.iter().any(|v| v == "domain:api.example.com"))
            })
            .expect("via-node rule missing");
        assert_eq!(
            via_rule["outboundTag"],
            crate::config::common::outbound_tag(&nodes[1], 1),
            "{via_rule}"
        );

        for outbound in config["outbounds"].as_array().unwrap() {
            let mark = &outbound["streamSettings"]["sockopt"]["mark"];
            if outbound["protocol"] == "blackhole" || outbound["protocol"] == "dns" {
                assert!(mark.is_null(), "{outbound}");
            } else {
                assert_eq!(
                    mark, 255,
                    "dialing outbound must carry the fwmark: {outbound}"
                );
            }
        }
    }

    #[test]
    fn test_xray_no_fwmark_when_tun_disabled() {
        let config = XrayGenerator
            .generate(&[xray_vless_with_xtls()], &[], &AppSettings::default())
            .unwrap();

        for outbound in config["outbounds"].as_array().unwrap() {
            assert!(outbound["streamSettings"]["sockopt"]["mark"].is_null());
        }
    }

    #[test]
    fn test_xray_tun_default_and_preset_domestic_routes_direct_while_none_stays_default() {
        use crate::models::{DnsConfig, DnsProtocol, DnsServerConfig, builtin_dns_presets};

        for (dns, expected_domestic) in [
            (
                DnsConfig {
                    enabled: true,
                    ..DnsConfig::default()
                },
                "223.5.5.5",
            ),
            (
                {
                    let mut d = DnsConfig::default();
                    d.apply_dns_preset(&builtin_dns_presets()[0]);
                    d
                },
                "1.0.0.1",
            ),
        ] {
            let mut settings = AppSettings::default();
            settings.tun.enabled = true;
            settings.dns = dns;

            let config = XrayGenerator
                .generate(&[xray_vless_with_xtls()], &[], &settings)
                .unwrap();

            let servers = config["dns"]["servers"].as_array().unwrap();
            assert!(
                servers
                    .iter()
                    .any(|s| s["tag"] == "dns-direct" && s["address"] == expected_domestic),
                "domestic server must get dns-direct tag under xray TUN: {servers:?}"
            );
            let rules = config["routing"]["rules"].as_array().unwrap();
            assert!(rules.iter().any(|r| {
                r["inboundTag"] == serde_json::json!(["dns-direct"]) && r["outboundTag"] == "direct"
            }));
        }

        // Custom server with detour: None keeps default-route behavior (no dns-direct on user server).
        let mut settings = AppSettings::default();
        settings.tun.enabled = true;
        settings.dns.enabled = true;
        settings.dns.servers = vec![DnsServerConfig {
            tag: "custom".to_string(),
            protocol: DnsProtocol::Udp,
            address: "9.9.9.9".to_string(),
            port: None,
            detour: None,
        }];
        let config = XrayGenerator
            .generate(&[xray_vless_with_xtls()], &[], &settings)
            .unwrap();
        let servers = config["dns"]["servers"].as_array().unwrap();
        assert!(
            servers
                .iter()
                .all(|s| s["address"] != "9.9.9.9" || s.get("tag").is_none())
        );
    }

    #[test]
    fn xray_refuses_h2_transport_node() {
        let node = ProxyNode::Vless(VlessConfig {
            address: "h2.example.com".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
            encryption: Some("none".into()),
            flow: None,
            transport: TransportSettings::H2(H2Settings {
                host: Vec::new(),
                path: String::new(),
            }),
            tls: Some(TlsSettings::default()),
            remark: Some("H2 Node".into()),
        });

        let err = XrayGenerator
            .generate(&[node], &[], &AppSettings::default())
            .unwrap_err();
        assert!(
            matches!(
                err,
                ConfigError::UnsupportedTransport {
                    backend: BackendType::Xray,
                    ..
                }
            ),
            "{err:?}"
        );
    }
}
