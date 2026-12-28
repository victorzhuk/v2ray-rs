use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use v2ray_rs_core::models::{ProxyNode, TransportSettings};
use v2ray_rs_subscription::parse_json_subscription;

const BUNDLE_SAMPLE: &str = include_str!("fixtures/bundle_sample.json");

#[test]
fn bundle_fixture_yields_24_nodes_with_expected_transport_mix() {
    let import = parse_json_subscription(BUNDLE_SAMPLE).expect("bundle format detected");

    assert_eq!(import.result.errors.len(), 0, "{:?}", import.result.errors);
    assert_eq!(import.result.nodes.len(), 24);

    let mut xhttp = 0;
    let mut tls = 0;
    let mut reality = 0;
    for node in &import.result.nodes {
        let ProxyNode::Vless(cfg) = &node.node else {
            panic!("expected all fixture nodes to be vless");
        };
        if matches!(cfg.transport, TransportSettings::Xhttp(_)) {
            xhttp += 1;
        }
        if let Some(t) = &cfg.tls {
            if t.reality {
                reality += 1;
            } else {
                tls += 1;
            }
        }
    }

    assert_eq!(xhttp, 5, "expected 5 xhttp nodes");
    assert_eq!(tls, 1, "expected 1 plain-tls node");
    assert_eq!(reality, 5, "expected 5 reality nodes");

    let profile = import.profile.expect("profile extracted from first entry");
    assert_eq!(profile.rules.len(), 4, "{:?}", profile.rules);
    assert!(
        profile
            .skipped
            .iter()
            .any(|warning| warning.contains("dns-out")),
        "{:?}",
        profile.skipped
    );
    assert!(
        profile
            .skipped
            .iter()
            .any(|warning| warning.contains("no supported match condition")),
        "{:?}",
        profile.skipped
    );
    let dns = profile.dns.expect("dns profile extracted");
    assert_eq!(dns.servers.len(), 4);
    assert!(dns.enabled);
    assert!(dns.use_custom_rules);
}

#[test]
fn base64_wrapped_bundle_is_detected() {
    let encoded = STANDARD.encode(BUNDLE_SAMPLE);
    let import = parse_json_subscription(&encoded).expect("base64-wrapped bundle detected");
    assert_eq!(import.result.nodes.len(), 24);
}

#[test]
fn base64_uri_list_is_not_a_bundle() {
    let uris = "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443#Test\nss://YWVzLTI1Ni1nY206c2VjcmV0@ss.example.com:8388#SS";
    let encoded = STANDARD.encode(uris);
    assert!(
        parse_json_subscription(&encoded).is_none(),
        "a base64 URI list must fall through to the URI parser, not the JSON importer"
    );
}

#[test]
fn bare_object_single_config_is_accepted() {
    let single = serde_json::json!({
        "remarks": "Solo Node",
        "dns": { "servers": ["1.1.1.1"] },
        "routing": { "rules": [] },
        "inbounds": [],
        "outbounds": [
            {
                "tag": "proxy",
                "protocol": "vless",
                "settings": {
                    "vnext": [{
                        "address": "solo.example.net",
                        "port": 443,
                        "users": [{"id": "00000000-0000-4000-8000-000000000099", "encryption": "none"}]
                    }]
                },
                "streamSettings": { "network": "tcp" }
            },
            {"tag": "direct", "protocol": "freedom", "settings": {}}
        ]
    });

    let import =
        parse_json_subscription(&single.to_string()).expect("bare object accepted as a bundle");
    assert_eq!(import.result.nodes.len(), 1);
    assert_eq!(import.result.nodes[0].node.address(), "solo.example.net");
}

#[test]
fn unsupported_transport_lands_in_errors_not_nodes() {
    let bundle = serde_json::json!([
        {
            "remarks": "Bad Transport",
            "dns": {},
            "routing": { "rules": [] },
            "inbounds": [],
            "outbounds": [
                {
                    "tag": "proxy",
                    "protocol": "vless",
                    "settings": {
                        "vnext": [{
                            "address": "kcp.example.net",
                            "port": 443,
                            "users": [{"id": "00000000-0000-4000-8000-000000000098", "encryption": "none"}]
                        }]
                    },
                    "streamSettings": { "network": "kcp" }
                },
                {"tag": "direct", "protocol": "freedom", "settings": {}}
            ]
        }
    ]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle format detected");
    assert_eq!(import.result.nodes.len(), 0);
    assert_eq!(import.result.errors.len(), 1);
    assert!(import.result.errors[0].1.to_string().contains("kcp"));
}

#[test]
fn bracketed_ipv6_outbound_is_normalized() {
    let bundle = serde_json::json!([{
        "remarks": "V6",
        "outbounds": [
            vless_outbound(
                "proxy",
                "[2001:db8::1]",
                serde_json::json!({"network": "tcp"})
            )
        ]
    }]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle format detected");
    assert_eq!(import.result.errors.len(), 0, "{:?}", import.result.errors);
    assert_eq!(import.result.nodes.len(), 1);
    assert_eq!(import.result.nodes[0].node.address(), "2001:db8::1");
}

fn vless_outbound(tag: &str, address: &str, stream: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "tag": tag,
        "protocol": "vless",
        "settings": {
            "vnext": [{
                "address": address,
                "port": 443,
                "users": [{"id": "00000000-0000-4000-8000-000000000097", "encryption": "none"}]
            }]
        },
        "streamSettings": stream
    })
}

fn flat_outbound(protocol: &str, settings: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "tag": "proxy",
        "protocol": protocol,
        "settings": settings
    })
}

#[test]
fn allow_insecure_json_outbound_is_skipped_with_warning() {
    let bundle = serde_json::json!([
        {
            "remarks": "Insecure",
            "outbounds": [
                vless_outbound(
                    "proxy",
                    "insecure.example.net",
                    serde_json::json!({
                        "network": "tcp",
                        "security": "tls",
                        "tlsSettings": {"allowInsecure": true}
                    })
                )
            ]
        },
        {
            "remarks": "Valid",
            "outbounds": [
                vless_outbound(
                    "proxy",
                    "valid.example.net",
                    serde_json::json!({
                        "network": "tcp",
                        "security": "tls",
                        "tlsSettings": {"allowInsecure": false}
                    })
                )
            ]
        }
    ]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    assert_eq!(import.result.nodes.len(), 1);
    assert_eq!(import.result.nodes[0].node.address(), "valid.example.net");
    assert_eq!(import.result.errors.len(), 1);
    assert!(
        import.result.errors[0]
            .1
            .to_string()
            .contains("allowInsecure")
    );
}

#[test]
fn multi_axis_and_dns_outbound_rules_are_dropped_whole() {
    let bundle = serde_json::json!({
        "remarks": "Rules",
        "dns": {},
        "inbounds": [],
        "outbounds": [
            vless_outbound(
                "proxy",
                "rules.example.net",
                serde_json::json!({"network": "tcp"})
            ),
            {"tag": "direct", "protocol": "freedom", "settings": {}},
            {"tag": "block", "protocol": "blackhole", "settings": {}},
            {"tag": "dns-out", "protocol": "dns"}
        ],
        "routing": {
            "rules": [
                {"type": "field", "outboundTag": "dns-out", "port": "53"},
                {"type": "field", "outboundTag": "block", "network": "udp", "port": "443"},
                {"type": "field", "outboundTag": "block", "domain": ["regexp:.*"], "ip": ["geoip:private"]},
                {"type": "field", "outboundTag": "direct", "ip": ["geoip:private"], "network": "tcp,udp"},
                {"type": "field", "outboundTag": "direct", "ip": ["999.1.1.1/24"]},
                {"type": "field", "outboundTag": "proxy", "domain": ["domain:bad_domain.com"]}
            ]
        }
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    assert_eq!(profile.rules.len(), 1, "{:?}", profile.rules);
    assert_eq!(
        profile.rules[0].action,
        v2ray_rs_core::models::RuleAction::Direct
    );
    assert!(matches!(
        profile.rules[0].match_condition,
        v2ray_rs_core::models::RuleMatch::GeoIp { .. }
    ));
    for expected in [
        "dns-out",
        "combines 2 match conditions",
        "invalid ip matcher",
        "invalid domain pattern",
    ] {
        assert!(
            profile
                .skipped
                .iter()
                .any(|warning| warning.contains(expected)),
            "missing warning {expected:?}: {:?}",
            profile.skipped
        );
    }
}

#[test]
fn invalid_dns_servers_and_hosts_are_dropped_with_warnings() {
    let bundle = serde_json::json!({
        "remarks": "DNS",
        "outbounds": [
            vless_outbound(
                "proxy",
                "dns.example.net",
                serde_json::json!({"network": "tcp"})
            )
        ],
        "dns": {
            "servers": [
                "1.1.1.1",
                "999.999.999.999",
                {"address": "bad host", "domains": ["domain:example.com"]},
                {"address": "8.8.8.8", "domains": ["domain:bad_domain.com"]}
            ],
            "hosts": {
                "ok.example.com": "1.2.3.4",
                "bad.example.com": "not-an-ip"
            }
        },
        "routing": {"rules": []}
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    let dns = profile.dns.expect("dns profile kept");
    assert_eq!(dns.servers.len(), 2, "{:?}", dns.servers);
    assert_eq!(dns.rules.len(), 0, "{:?}", dns.rules);
    assert_eq!(dns.hosts.len(), 1, "{:?}", dns.hosts);
    assert_eq!(dns.hosts[0].domain, "ok.example.com");
    for expected in [
        "invalid address 'bad host'",
        "invalid entry",
        "invalid domain matcher",
    ] {
        assert!(
            profile
                .skipped
                .iter()
                .any(|warning| warning.contains(expected)),
            "missing warning {expected:?}: {:?}",
            profile.skipped
        );
    }
}

#[test]
fn xray_local_dns_schemes_and_pseudo_servers_are_refused() {
    let bundle = serde_json::json!({
        "remarks": "DNS Local",
        "outbounds": [
            vless_outbound(
                "proxy",
                "dns.example.net",
                serde_json::json!({"network": "tcp"})
            )
        ],
        "dns": {
            "servers": [
                "https+local://1.1.1.1/dns-query",
                "quic+local://dns.adguard.com:853",
                "tcp+local://223.5.5.5:5353",
                "localhost",
                "fakedns",
                "https://dns.example.com/custom-endpoint"
            ]
        },
        "routing": {"rules": []}
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    assert!(profile.dns.is_none(), "{:?}", profile.dns);

    for expected in [
        "unsupported '+local' server",
        "localhost",
        "fakedns",
        "https://dns.example.com/custom-endpoint",
    ] {
        assert!(
            profile
                .skipped
                .iter()
                .any(|warning| warning.contains(expected)),
            "missing warning {expected:?}: {:?}",
            profile.skipped
        );
    }
}

#[test]
fn dns_refusal_diagnostics_bound_huge_scheme_and_custom_doh_path() {
    let scheme = "x".repeat(8_000);
    let path = format!("/{}", "p".repeat(8_000));
    let bundle = serde_json::json!({
        "remarks": "DNS Diagnostics",
        "outbounds": [
            vless_outbound(
                "proxy",
                "dns.example.net",
                serde_json::json!({"network": "tcp"})
            )
        ],
        "dns": {
            "servers": [
                format!("{scheme}://dns.example.com/dns-query"),
                format!("https://dns.example.com{path}")
            ]
        },
        "routing": {"rules": []}
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    assert!(profile.dns.is_none(), "{:?}", profile.dns);

    let scheme_warning = profile
        .skipped
        .iter()
        .find(|w| w.contains("dns server 0"))
        .expect("scheme diagnostic");
    assert!(
        scheme_warning.contains("unsupported DNS scheme"),
        "{scheme_warning}"
    );
    assert!(scheme_warning.len() <= 400, "{scheme_warning}");
    assert!(
        !scheme_warning.contains(&"x".repeat(256)),
        "{scheme_warning}"
    );

    let path_warning = profile
        .skipped
        .iter()
        .find(|w| w.contains("dns server 1"))
        .expect("path diagnostic");
    assert!(
        path_warning.contains("unsupported custom DoH path"),
        "{path_warning}"
    );
    assert!(path_warning.len() <= 400, "{path_warning}");
    assert!(!path_warning.contains(&"p".repeat(256)), "{path_warning}");
}

#[test]
fn wildcard_full_domain_is_skipped_and_wildcard_or_tld_dns_suffix_accepted() {
    use v2ray_rs_core::models::{DnsRuleMatch, RuleMatch};

    let bundle = serde_json::json!({
        "remarks": "Matchers",
        "outbounds": [
            vless_outbound(
                "proxy",
                "match.example.net",
                serde_json::json!({"network": "tcp"})
            ),
            {"tag": "direct", "protocol": "freedom", "settings": {}}
        ],
        "dns": {
            "servers": [
                {
                    "address": "1.1.1.1",
                    "domains": [
                        "domain:*.example.com",
                        "domain:cn",
                        "full:*.example.com",
                        "full:api.example.com"
                    ]
                }
            ]
        },
        "routing": {
            "rules": [
                {
                    "type": "field",
                    "outboundTag": "proxy",
                    "domain": ["full:*.example.com", "full:exact.example.com"]
                }
            ]
        }
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    assert_eq!(profile.rules.len(), 1, "{:?}", profile.rules);
    assert_eq!(
        profile.rules[0].match_condition,
        RuleMatch::DomainFull {
            domain: "exact.example.com".into()
        }
    );
    assert!(
        profile
            .skipped
            .iter()
            .any(|w| w.contains("routing rule 0") && w.contains("*.example.com")),
        "{:?}",
        profile.skipped
    );

    let dns = profile.dns.expect("dns profile kept");
    dns.validate().expect("imported dns profile must validate");
    assert_eq!(
        dns.rules
            .iter()
            .map(|r| &r.match_condition)
            .collect::<Vec<_>>(),
        vec![
            &DnsRuleMatch::DomainSuffix {
                suffix: "*.example.com".into()
            },
            &DnsRuleMatch::DomainSuffix {
                suffix: "cn".into()
            },
            &DnsRuleMatch::DomainFull {
                domain: "api.example.com".into()
            },
        ]
    );
    assert!(
        profile
            .skipped
            .iter()
            .any(|w| w.contains("dns server 0") && w.contains("full:*.example.com")),
        "{:?}",
        profile.skipped
    );
}

#[test]
fn xray_directives_and_control_characters_are_not_keywords() {
    use v2ray_rs_core::models::RuleMatch;

    let bundle = serde_json::json!({
        "remarks": "Matchers",
        "outbounds": [
            vless_outbound(
                "proxy",
                "match.example.net",
                serde_json::json!({"network": "tcp"})
            ),
            {"tag": "direct", "protocol": "freedom", "settings": {}}
        ],
        "routing": {
            "rules": [
                {
                    "type": "field",
                    "outboundTag": "direct",
                    "domain": [
                        "ext:custom.dat:ads",
                        "ext-domain:custom.dat:ads",
                        "regexp:ads",
                        "exa\u{1f}mple.com",
                        "domain:ok.com"
                    ]
                }
            ]
        }
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    assert_eq!(profile.rules.len(), 1, "{:?}", profile.rules);
    assert_eq!(
        profile.rules[0].match_condition,
        RuleMatch::Domain {
            pattern: "ok.com".into()
        }
    );
    assert_eq!(profile.skipped.len(), 4, "{:?}", profile.skipped);
    for directive in [
        "ext:custom.dat:ads",
        "ext-domain:custom.dat:ads",
        "regexp:ads",
    ] {
        assert!(
            profile
                .skipped
                .iter()
                .any(|w| w.contains("unsupported domain matcher") && w.contains(directive)),
            "missing warning for {directive:?}: {:?}",
            profile.skipped
        );
    }
    assert!(
        profile
            .skipped
            .iter()
            .any(|w| w.contains("domain matcher contains control characters")),
        "{:?}",
        profile.skipped
    );
    assert!(
        profile
            .skipped
            .iter()
            .all(|w| !w.contains('\u{1f}') && !w.contains("exa")),
        "{:?}",
        profile.skipped
    );
}

#[test]
fn dns_directives_and_control_characters_are_not_keywords() {
    use v2ray_rs_core::models::DnsRuleMatch;

    let bundle = serde_json::json!({
        "remarks": "Matchers",
        "outbounds": [
            vless_outbound(
                "proxy",
                "match.example.net",
                serde_json::json!({"network": "tcp"})
            )
        ],
        "dns": {
            "servers": [
                {
                    "address": "1.1.1.1",
                    "domains": ["ext:custom.dat:cn", "a\u{0}b.com", "domain:ok.com"]
                }
            ]
        },
        "routing": {"rules": []}
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    let dns = profile.dns.expect("dns profile kept");
    assert_eq!(dns.rules.len(), 1, "{:?}", dns.rules);
    assert_eq!(
        dns.rules[0].match_condition,
        DnsRuleMatch::DomainSuffix {
            suffix: "ok.com".into()
        }
    );
    assert_eq!(profile.skipped.len(), 2, "{:?}", profile.skipped);
    assert!(
        profile
            .skipped
            .iter()
            .any(|w| w.contains("unsupported domain matcher") && w.contains("ext:custom.dat:cn")),
        "{:?}",
        profile.skipped
    );
    assert!(
        profile
            .skipped
            .iter()
            .any(|w| w.contains("domain matcher contains control characters")),
        "{:?}",
        profile.skipped
    );
    assert!(
        profile
            .skipped
            .iter()
            .all(|w| !w.contains('\u{0}') && !w.contains("a\u{0}b")),
        "{:?}",
        profile.skipped
    );
}

#[test]
fn routing_rules_over_cap_drops_profile_rules() {
    let domains: Vec<String> = (0..1_025).map(|i| format!("domain:a{i}.com")).collect();
    let bundle = serde_json::json!([{
        "remarks": "Rules",
        "outbounds": [
            vless_outbound("proxy", "rules.example.net", serde_json::json!({"network": "tcp"})),
            {"tag": "direct", "protocol": "freedom", "settings": {}}
        ],
        "routing": {
            "rules": [
                {"type": "field", "outboundTag": "direct", "domain": domains}
            ]
        }
    }]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");

    assert!(profile.rules.is_empty());
    assert!(
        profile.skipped.iter().any(|w| w.contains("rule limit")),
        "{:?}",
        profile.skipped
    );
}

#[test]
fn invalid_matcher_past_the_rule_cap_keeps_the_valid_prefix() {
    let mut domains: Vec<String> = (0..1_024).map(|i| format!("domain:a{i}.com")).collect();
    domains.push("full:*.late.example.com".to_string());
    let bundle = serde_json::json!([{
        "remarks": "Rules",
        "outbounds": [
            vless_outbound("proxy", "rules.example.net", serde_json::json!({"network": "tcp"})),
            {"tag": "direct", "protocol": "freedom", "settings": {}}
        ],
        "routing": {
            "rules": [
                {"type": "field", "outboundTag": "direct", "domain": domains}
            ]
        }
    }]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");

    assert_eq!(profile.rules.len(), 1_024, "{:?}", profile.skipped);
    assert!(
        profile.skipped.iter().all(|w| !w.contains("rule limit")),
        "{:?}",
        profile.skipped
    );
    assert!(
        profile
            .skipped
            .iter()
            .any(|w| w.contains("routing rule 0") && w.contains("*.late.example.com")),
        "{:?}",
        profile.skipped
    );
}

#[test]
fn dns_collections_over_cap_drop_dns_profile() {
    let servers_33: Vec<String> = (0..33).map(|i| format!("dns{i}.example.com")).collect();
    let domains_1025: Vec<String> = (0..1_025)
        .map(|i| format!("domain:d{i}.example.com"))
        .collect();
    let hosts_1025: serde_json::Map<String, serde_json::Value> = (0..1_025)
        .map(|i| {
            (
                format!("h{i}.example.com"),
                serde_json::Value::String("1.2.3.4".into()),
            )
        })
        .collect();

    let cases = [
        (serde_json::json!({"servers": servers_33}), "server limit"),
        (
            serde_json::json!({"servers": [{"address": "1.1.1.1", "domains": domains_1025}]}),
            "rule limit",
        ),
        (
            serde_json::json!({"servers": ["1.1.1.1"], "hosts": hosts_1025}),
            "host limit",
        ),
    ];

    for (dns, expected) in cases {
        let bundle = serde_json::json!([{
            "remarks": "DNS",
            "outbounds": [
                vless_outbound("proxy", "dns.example.net", serde_json::json!({"network": "tcp"}))
            ],
            "dns": dns
        }]);
        let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
        let profile = import.profile.expect("profile extracted");
        assert!(profile.dns.is_none(), "dns profile must be dropped");
        assert!(
            profile.skipped.iter().any(|w| w.contains(expected)),
            "missing {expected:?}: {:?}",
            profile.skipped
        );
    }
}

#[test]
fn imported_dns_refuses_non_public_literals_and_local_detour() {
    let bundle = serde_json::json!({
        "remarks": "DNS Public",
        "outbounds": [
            vless_outbound("proxy", "dns.example.net", serde_json::json!({"network": "tcp"}))
        ],
        "dns": {
            "servers": [
                "tcp+local://1.1.1.1",
                "https://127.0.0.1/dns-query",
                "0.0.0.0",
                "tcp://169.254.169.254",
                "tcp://192.168.1.53",
                "tcp://[::1]",
                "tcp://[fe80::1]",
                "1.1.1.1"
            ]
        },
        "routing": {"rules": []}
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    let dns = profile.dns.expect("dns profile kept");
    assert_eq!(dns.servers.len(), 1, "{:?}", dns.servers);
    assert_eq!(dns.servers[0].address, "1.1.1.1");
    assert_eq!(dns.servers[0].detour, None);
    assert_eq!(profile.skipped.len(), 7, "{:?}", profile.skipped);
}

#[test]
fn imported_dns_refuses_local_host_aliases_and_noncanonical_numeric_hosts() {
    let rejected = [
        "foo.localhost",
        "localhost.",
        "localdomain",
        "sub.localdomain",
        "ip6-localhost",
        "ip6-loopback",
        "2130706433",
        "0x7f000001",
        "0x7f.00.0.1",
        "0x7f.00.1",
        "0x7f.00",
        "0177.0.0.1",
        "127.1",
        "127.0.0.1.",
        "tcp://foo.localhost",
        "https://sub.localhost/dns-query",
        "tcp://localdomain",
        "tcp://ip6-localhost",
        "tcp://ip6-loopback",
        "tcp://0x7f000001",
        "tcp://0177.0.0.1",
        "tcp://127.1",
        "https://[::127.0.0.1]/dns-query",
        "https://[::ffff:0:127.0.0.1]/dns-query",
        "tcp://[64:ff9b:1::1]",
        "tcp://[2002:7f00:1::]",
    ];
    let public = [
        "1.1.1.1",
        "dns.example.com",
        "dns.adguard.com",
        "tcp://dns.example.com",
        "https://dns.example.com/dns-query",
        "tcp://[2606:4700:4700::1111]",
        "tcp://[2002:808:808::1]",
    ];

    let mut servers: Vec<serde_json::Value> = rejected
        .iter()
        .map(|server| serde_json::Value::String((*server).to_string()))
        .collect();
    servers.extend(
        public
            .iter()
            .map(|server| serde_json::Value::String((*server).to_string())),
    );

    let bundle = serde_json::json!({
        "remarks": "DNS Local Hosts",
        "outbounds": [
            vless_outbound("proxy", "dns.example.net", serde_json::json!({"network": "tcp"}))
        ],
        "dns": {"servers": servers},
        "routing": {"rules": []}
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    let dns = profile.dns.expect("dns profile kept");
    assert_eq!(dns.servers.len(), public.len(), "{:?}", dns.servers);
    assert_eq!(
        profile.skipped.len(),
        rejected.len(),
        "{:?}",
        profile.skipped
    );
}

#[test]
fn imported_dns_zero_port_is_dropped() {
    let bundle = serde_json::json!({
        "remarks": "DNS Zero Port",
        "outbounds": [
            vless_outbound(
                "proxy",
                "dns-zero.example.net",
                serde_json::json!({"network": "tcp"})
            )
        ],
        "dns": {
            "servers": [
                {"address": "https://1.1.1.1:0/dns-query"}
            ]
        },
        "routing": {"rules": []}
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    assert_eq!(import.result.errors.len(), 0, "{:?}", import.result.errors);
    assert_eq!(import.result.nodes.len(), 1);
    assert_eq!(
        import.result.nodes[0].node.address(),
        "dns-zero.example.net"
    );
    let profile = import.profile.expect("profile extracted");
    assert!(profile.dns.is_none(), "{:?}", profile.dns);
    assert!(
        profile
            .skipped
            .iter()
            .any(|warning| warning.contains("dns profile invalid")),
        "missing dns profile diagnostic: {:?}",
        profile.skipped
    );
}

#[test]
fn imported_hosts_refuse_non_public_literals() {
    let bundle = serde_json::json!({
        "remarks": "DNS Hosts",
        "outbounds": [
            vless_outbound("proxy", "dns.example.net", serde_json::json!({"network": "tcp"}))
        ],
        "dns": {
            "servers": ["1.1.1.1"],
            "hosts": {
                "a.example.com": "127.0.0.1",
                "b.example.com": "1.2.3.4"
            }
        },
        "routing": {"rules": []}
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    let dns = profile.dns.expect("dns profile kept");
    assert_eq!(dns.hosts.len(), 1, "{:?}", dns.hosts);
    assert_eq!(dns.hosts[0].domain, "b.example.com");
}

#[test]
fn tls_alpn_empty_tokens_are_dropped() {
    let bundle = serde_json::json!([{
        "remarks": "ALPN",
        "outbounds": [
            vless_outbound(
                "proxy",
                "alpn.example.net",
                serde_json::json!({
                    "network": "tcp",
                    "security": "tls",
                    "tlsSettings": {"alpn": ["h2", "", "http/1.1", ""]}
                })
            )
        ]
    }]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle format detected");
    assert_eq!(import.result.errors.len(), 0, "{:?}", import.result.errors);
    assert_eq!(import.result.nodes.len(), 1);
    let ProxyNode::Vless(cfg) = &import.result.nodes[0].node else {
        panic!("expected Vless")
    };
    let tls = cfg.tls.as_ref().expect("tls settings");
    assert_eq!(tls.alpn, vec!["h2".to_string(), "http/1.1".to_string()]);
}

#[test]
fn huge_invalid_matchers_are_bounded_in_retained_diagnostics() {
    let huge_domain = format!("full:{}.bad_domain", "x".repeat(8_000));
    let huge_dns = format!("domain:{}.bad_domain", "d".repeat(8_000));
    let bundle = serde_json::json!({
        "remarks": "Huge Matchers",
        "outbounds": [
            vless_outbound(
                "proxy",
                "huge.example.net",
                serde_json::json!({"network": "tcp"})
            ),
            {"tag": "direct", "protocol": "freedom", "settings": {}}
        ],
        "routing": {
            "rules": [
                {"type": "field", "outboundTag": "direct", "domain": [huge_domain]}
            ]
        },
        "dns": {
            "servers": [
                {"address": "1.1.1.1", "domains": [huge_dns]}
            ]
        }
    });

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    let rule_warning = profile
        .skipped
        .iter()
        .find(|w| w.contains("routing rule 0"))
        .expect("rule diagnostic");
    assert!(
        rule_warning.contains("invalid domain pattern"),
        "{rule_warning}"
    );
    assert!(rule_warning.chars().count() <= 400, "{rule_warning}");
    assert!(!rule_warning.contains(&"x".repeat(256)), "{rule_warning}");

    let dns_warning = profile
        .skipped
        .iter()
        .find(|w| w.contains("dns server 0"))
        .expect("dns diagnostic");
    assert!(
        dns_warning.contains("invalid domain matcher"),
        "{dns_warning}"
    );
    assert!(dns_warning.chars().count() <= 400, "{dns_warning}");
    assert!(!dns_warning.contains(&"d".repeat(256)), "{dns_warning}");
}

#[test]
fn control_characters_are_escaped_in_retained_diagnostics() {
    let bundle = serde_json::json!([
        {
            "remarks": "bad\u{1b}[31m\nlabel",
            "outbounds": [
                vless_outbound(
                    "proxy",
                    "diag.example.net",
                    serde_json::json!({"network": "tcp"})
                ),
                {"tag": "direct", "protocol": "freedom", "settings": {}}
            ],
            "routing": {
                "rules": [
                    {
                        "type": "field\u{1b}\nforged",
                        "outboundTag": "direct"
                    },
                    {
                        "type": "field",
                        "outboundTag": "direct\u{1b}[31m\nforged"
                    },
                    {
                        "type": "field",
                        "outboundTag": "direct",
                        "ip": ["bad\u{1b}[31m\n1.2.3.4"]
                    }
                ]
            },
            "dns": {
                "servers": [
                    "1.1.1.1",
                    "bad\u{1b}[31m\nhost"
                ],
                "hosts": {
                    "bad\u{1b}\n.example.com": "1.2.3.4"
                }
            }
        },
        {
            "remarks": "broken\u{1b}[31m\nlabel",
            "outbounds": [
                {
                    "tag": "proxy",
                    "protocol": "bad\u{1b}[31m\nproto",
                    "settings": {}
                }
            ],
            "routing": {"rules": []}
        }
    ]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    let all_warnings: Vec<&str> = profile.skipped.iter().map(String::as_str).collect();
    assert!(
        all_warnings
            .iter()
            .any(|w| w.contains("unsupported rule type")),
        "{all_warnings:?}"
    );
    assert!(
        all_warnings
            .iter()
            .any(|w| w.contains("unknown outboundTag")),
        "{all_warnings:?}"
    );
    assert!(
        all_warnings
            .iter()
            .any(|w| w.contains("invalid ip matcher")),
        "{all_warnings:?}"
    );
    assert!(
        all_warnings
            .iter()
            .any(|w| w.contains("invalid dns address") || w.contains("invalid address")),
        "{all_warnings:?}"
    );
    assert!(
        all_warnings.iter().any(|w| w.contains("invalid entry")),
        "{all_warnings:?}"
    );
    for warning in &all_warnings {
        assert!(
            !warning.chars().any(char::is_control),
            "diagnostic retains a raw control character: {warning:?}"
        );
    }
    assert!(
        all_warnings
            .iter()
            .any(|w| w.contains("\\u{1b}") || w.contains("\\n")),
        "{all_warnings:?}"
    );
    assert_eq!(import.result.errors.len(), 2, "{:?}", import.result.errors);
    for (uri, error) in &import.result.errors {
        assert!(!uri.chars().any(char::is_control), "{uri:?}");
        let reason = error.to_string();
        assert!(
            !reason.chars().any(char::is_control),
            "error reason retains a raw control character: {reason:?}"
        );
    }
}

#[test]
fn skipped_entries_over_cap_are_summarized() {
    let mut entries = vec![serde_json::json!({
        "remarks": "N0",
        "outbounds": [vless_outbound("proxy", "n0.example.net", serde_json::json!({"network": "tcp"}))]
    })];
    for i in 1..150 {
        entries.push(serde_json::json!({
            "remarks": format!("N{i}"),
            "outbounds": [vless_outbound("proxy", &format!("n{i}.example.net"), serde_json::json!({"network": "tcp"}))],
            "routing": {"rules": []}
        }));
    }
    let bundle = serde_json::Value::Array(entries);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");

    assert_eq!(profile.skipped.len(), 101);
    assert!(
        profile.skipped[100].starts_with("49 more skipped entries"),
        "{:?}",
        profile.skipped[100]
    );
}

#[test]
fn flat_vless_outbound_is_imported() {
    let bundle = serde_json::json!([{
        "remarks": "Flat VLESS",
        "outbounds": [
            {
                "tag": "proxy",
                "protocol": "vless",
                "settings": {
                    "address": "flat-vless.example.net",
                    "port": 443,
                    "id": "00000000-0000-4000-8000-0000000000a1",
                    "encryption": "none",
                    "flow": "xtls-rprx-vision"
                },
                "streamSettings": {
                    "network": "tcp",
                    "security": "tls",
                    "tlsSettings": {
                        "serverName": "flat-vless.example.net",
                        "fingerprint": "chrome"
                    }
                }
            }
        ]
    }]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle format detected");
    assert_eq!(import.result.errors.len(), 0, "{:?}", import.result.errors);
    assert_eq!(import.result.nodes.len(), 1);
    let ProxyNode::Vless(cfg) = &import.result.nodes[0].node else {
        panic!("expected Vless");
    };
    assert_eq!(cfg.address, "flat-vless.example.net");
    assert_eq!(cfg.port, 443);
    assert_eq!(cfg.uuid, "00000000-0000-4000-8000-0000000000a1");
    assert_eq!(cfg.encryption.as_deref(), Some("none"));
    assert_eq!(cfg.flow.as_deref(), Some("xtls-rprx-vision"));
}

#[test]
fn flat_vmess_outbound_is_imported() {
    let bundle = serde_json::json!([{
        "remarks": "Flat VMess",
        "outbounds": [
            {
                "tag": "proxy",
                "protocol": "vmess",
                "settings": {
                    "address": "flat-vmess.example.net",
                    "port": 443,
                    "id": "00000000-0000-4000-8000-0000000000a2",
                    "security": "aes-128-gcm"
                },
                "streamSettings": {"network": "tcp"}
            }
        ]
    }]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle format detected");
    assert_eq!(import.result.errors.len(), 0, "{:?}", import.result.errors);
    assert_eq!(import.result.nodes.len(), 1);
    let ProxyNode::Vmess(cfg) = &import.result.nodes[0].node else {
        panic!("expected Vmess");
    };
    assert_eq!(cfg.address, "flat-vmess.example.net");
    assert_eq!(cfg.port, 443);
    assert_eq!(cfg.uuid, "00000000-0000-4000-8000-0000000000a2");
    assert_eq!(cfg.security, "aes-128-gcm");
    assert_eq!(cfg.alter_id, 0);
}

#[test]
fn flat_trojan_outbound_is_imported() {
    let bundle = serde_json::json!([{
        "remarks": "Flat Trojan",
        "outbounds": [
            {
                "tag": "proxy",
                "protocol": "trojan",
                "settings": {
                    "address": "flat-trojan.example.net",
                    "port": 443,
                    "password": "secret"
                },
                "streamSettings": {
                    "network": "tcp",
                    "security": "tls",
                    "tlsSettings": {"serverName": "flat-trojan.example.net"}
                }
            }
        ]
    }]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle format detected");
    assert_eq!(import.result.errors.len(), 0, "{:?}", import.result.errors);
    assert_eq!(import.result.nodes.len(), 1);
    let ProxyNode::Trojan(cfg) = &import.result.nodes[0].node else {
        panic!("expected Trojan");
    };
    assert_eq!(cfg.address, "flat-trojan.example.net");
    assert_eq!(cfg.port, 443);
    assert_eq!(cfg.password, "secret");
    let tls = cfg.tls.as_ref().expect("tls settings");
    assert_eq!(tls.server_name.as_deref(), Some("flat-trojan.example.net"));
}

#[test]
fn flat_shadowsocks_outbound_is_imported() {
    let bundle = serde_json::json!([{
        "remarks": "Flat Shadowsocks",
        "outbounds": [
            {
                "tag": "proxy",
                "protocol": "shadowsocks",
                "settings": {
                    "address": "flat-ss.example.net",
                    "port": 8388,
                    "method": "aes-256-gcm",
                    "password": "secret"
                }
            }
        ]
    }]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle format detected");
    assert_eq!(import.result.errors.len(), 0, "{:?}", import.result.errors);
    assert_eq!(import.result.nodes.len(), 1);
    let ProxyNode::Shadowsocks(cfg) = &import.result.nodes[0].node else {
        panic!("expected Shadowsocks");
    };
    assert_eq!(cfg.address, "flat-ss.example.net");
    assert_eq!(cfg.port, 8388);
    assert_eq!(cfg.method, "aes-256-gcm");
    assert_eq!(cfg.password, "secret");
}

#[test]
fn nested_and_flat_outbounds_import_from_one_bundle() {
    let bundle = serde_json::json!([
        {
            "remarks": "Nested VLESS",
            "outbounds": [
                vless_outbound(
                    "proxy",
                    "nested-vless.example.net",
                    serde_json::json!({"network": "tcp"})
                )
            ]
        },
        {
            "remarks": "Flat VMess",
            "outbounds": [
                flat_outbound(
                    "vmess",
                    serde_json::json!({
                        "address": "flat-vmess.example.net",
                        "port": 443,
                        "id": "00000000-0000-4000-8000-0000000000a3",
                        "security": "auto"
                    })
                )
            ]
        },
        {
            "remarks": "Nested Trojan",
            "outbounds": [
                {
                    "tag": "proxy",
                    "protocol": "trojan",
                    "settings": {
                        "servers": [{
                            "address": "nested-trojan.example.net",
                            "port": 443,
                            "password": "secret"
                        }]
                    },
                    "streamSettings": {"network": "tcp"}
                }
            ]
        },
        {
            "remarks": "Flat Shadowsocks",
            "outbounds": [
                flat_outbound(
                    "shadowsocks",
                    serde_json::json!({
                        "address": "flat-ss.example.net",
                        "port": 8388,
                        "method": "aes-256-gcm",
                        "password": "secret"
                    })
                )
            ]
        }
    ]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle format detected");
    assert_eq!(import.result.errors.len(), 0, "{:?}", import.result.errors);
    let nodes: Vec<&ProxyNode> = import.result.nodes.iter().map(|n| &n.node).collect();
    assert_eq!(
        nodes.iter().map(|n| n.protocol_name()).collect::<Vec<_>>(),
        ["vless", "vmess", "trojan", "shadowsocks"]
    );
    assert_eq!(
        nodes.iter().map(|n| n.address()).collect::<Vec<_>>(),
        [
            "nested-vless.example.net",
            "flat-vmess.example.net",
            "nested-trojan.example.net",
            "flat-ss.example.net"
        ]
    );
}

#[test]
fn flat_outbound_without_address_or_port_is_skipped_with_existing_reason() {
    let cases = [
        (
            serde_json::json!({
                "address": "no-port.example.net",
                "id": "00000000-0000-4000-8000-0000000000a4"
            }),
            "vless: missing port",
        ),
        (
            serde_json::json!({
                "port": 443,
                "id": "00000000-0000-4000-8000-0000000000a5"
            }),
            "vless: missing address",
        ),
    ];

    for (settings, reason) in cases {
        let bundle = serde_json::json!([{
            "remarks": "Incomplete",
            "outbounds": [flat_outbound("vless", settings)]
        }]);

        let import = parse_json_subscription(&bundle.to_string()).expect("bundle format detected");
        assert_eq!(import.result.nodes.len(), 0, "{reason}");
        assert_eq!(import.result.errors.len(), 1, "{reason}");
        assert_eq!(
            import.result.errors[0].1.to_string(),
            format!("invalid URI format: {reason}")
        );
    }
}

#[test]
fn non_object_array_is_not_treated_as_bundle() {
    assert!(parse_json_subscription("[1, 2, 3]").is_none());
    assert!(parse_json_subscription(r#"[{"foo": 1}]"#).is_none());
}

#[test]
fn oversized_bundle_array_bails_early_without_profile() {
    let entry = serde_json::json!({"outbounds": []});
    let oversized: Vec<serde_json::Value> = (0..16_385).map(|_| entry.clone()).collect();
    let import = parse_json_subscription(&serde_json::to_string(&oversized).unwrap())
        .expect("oversized bundle reports error");
    assert!(import.result.nodes.is_empty());
    assert!(import.profile.is_none());
    assert_eq!(import.result.errors.len(), 1);
    assert!(import.result.errors[0].1.to_string().contains("maximum of"));
}

#[test]
fn unknown_stream_security_is_rejected_not_downgraded() {
    for security in ["xtls", "bogus"] {
        let bundle = serde_json::json!([{
            "remarks": "UnknownSec",
            "outbounds": [vless_outbound(
                "proxy",
                "bad.example.net",
                serde_json::json!({"network": "tcp", "security": security})
            )]
        }]);
        let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
        assert!(import.result.nodes.is_empty(), "security={security}");
        assert_eq!(import.result.errors.len(), 1, "security={security}");
    }
}

#[test]
fn rule_allowlist_drops_unknown_matchers_and_non_string_type() {
    let bundle = serde_json::json!([{
        "remarks": "Rules",
        "routing": {
            "rules": [
                {"type": "field", "outboundTag": "direct", "sourceIP": ["10.0.0.0/8"], "domain": ["example.com"]},
                {"type": "field", "outboundTag": "direct", "localIP": ["127.0.0.1"]},
                {"type": "field", "outboundTag": "direct", "process": ["curl"]},
                {"type": "field", "outboundTag": "direct", "vlessRoute": "1"},
                {"type": 123, "outboundTag": "direct", "domain": ["example.com"]},
                {"type": "field", "outboundTag": "direct", "ip": ["geoip:private"], "ruleTag": "priv", "enabled": true}
            ]
        },
        "outbounds": [
            vless_outbound("proxy", "ok.example.net", serde_json::json!({"network": "tcp"})),
            {"tag": "direct", "protocol": "freedom", "settings": {}}
        ]
    }]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    assert_eq!(profile.rules.len(), 1, "{:?}", profile.rules);
    assert!(
        profile.skipped.iter().any(|w| w.contains("sourceIP")),
        "{:?}",
        profile.skipped
    );
    assert!(
        profile.skipped.iter().any(|w| w.contains("localIP")),
        "{:?}",
        profile.skipped
    );
    assert!(
        profile.skipped.iter().any(|w| w.contains("process")),
        "{:?}",
        profile.skipped
    );
    assert!(
        profile.skipped.iter().any(|w| w.contains("vlessRoute")),
        "{:?}",
        profile.skipped
    );
    assert!(
        profile
            .skipped
            .iter()
            .any(|w| w.contains("non-string rule type")),
        "{:?}",
        profile.skipped
    );
}

#[test]
fn imported_dns_hosts_reject_local_domains_and_preserve_object_port() {
    let bundle = serde_json::json!([{
        "remarks": "Dns",
        "dns": {
            "servers": [
                {"address": "1.1.1.1", "port": 5353},
                {"address": "8.8.8.8", "port": 0}
            ],
            "hosts": {
                "localhost": "1.2.3.4",
                "foo.localhost": "1.2.3.4",
                "api.example.com": "1.2.3.4"
            }
        },
        "outbounds": [
            vless_outbound("proxy", "ok.example.net", serde_json::json!({"network": "tcp"}))
        ]
    }]);

    let import = parse_json_subscription(&bundle.to_string()).expect("bundle detected");
    let profile = import.profile.expect("profile extracted");
    let dns = profile.dns.expect("dns extracted");
    assert_eq!(dns.servers.len(), 1);
    assert_eq!(dns.servers[0].port, Some(5353));
    assert_eq!(dns.hosts.len(), 1);
    assert_eq!(dns.hosts[0].domain, "api.example.com");
    assert!(
        profile
            .skipped
            .iter()
            .any(|w| w.contains("local or private domain")),
        "{:?}",
        profile.skipped
    );
    assert!(
        profile.skipped.iter().any(|w| w.contains("invalid port")),
        "{:?}",
        profile.skipped
    );
}
