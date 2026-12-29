use serde_json::json;
use v2ray_rs_core::models::{
    AppSettings, ManualNode, Preset, ProxyNode, RoutingRuleSet, Subscription, SubscriptionNode,
};
use v2ray_rs_core::resolve::LatencySnapshot;
use v2ray_rs_protocol::{
    Collection, CollectionLoadError, Event, Frame, MAX_FRAME_BYTES, ProtocolError,
    SnapshotAssembler, SnapshotBody, WorkspaceSnapshot, decode_raw_frame, encode_frame,
    split_snapshot,
};

fn make_manual_node(remark: String) -> ManualNode {
    let node: ProxyNode = serde_json::from_value(json!({
        "protocol": "vless",
        "address": "example.com",
        "port": 443,
        "uuid": "u",
        "remark": remark
    }))
    .expect("valid proxy node fixture");
    ManualNode::new(node)
}

fn make_preset(index: usize, pattern: String) -> Preset {
    serde_json::from_value(json!({
        "name": format!("preset-{index}"),
        "description": "oversized preset",
        "rules": [{
            "match_condition": { "type": "domain", "pattern": pattern },
            "action": "proxy"
        }]
    }))
    .expect("valid preset fixture")
}

fn make_subscription_node(remark: String) -> SubscriptionNode {
    serde_json::from_value(json!({
        "node": {
            "protocol": "vless",
            "address": "example.com",
            "port": 443,
            "uuid": "u",
            "remark": remark
        },
        "enabled": true
    }))
    .expect("valid subscription node fixture")
}

#[test]
fn oversized_core_collections_split_and_round_trip_through_frames() {
    let settings = AppSettings {
        socks_port: 10801,
        ..AppSettings::default()
    };

    let escaped_pattern = "r\"\\\n".repeat(MAX_FRAME_BYTES / 7 + 1024);
    let routing_rules: RoutingRuleSet = serde_json::from_value(json!({
        "rules": [{
            "id": "00000000-0000-0000-0000-000000000001",
            "match_condition": { "type": "domain", "pattern": escaped_pattern },
            "action": "proxy",
            "enabled": true,
            "group": "oversized"
        }]
    }))
    .expect("valid routing rule set fixture");
    assert!(serde_json::to_string(&routing_rules).unwrap().len() > MAX_FRAME_BYTES);

    let latency: LatencySnapshot = serde_json::from_value(json!({
        "samples": [{
            "node_ref": {
                "type": "manual",
                "node_id": "00000000-0000-0000-0000-000000000002"
            },
            "sample": { "latency_ms": 37, "measured_at": "2026-01-02T03:04:05Z" }
        }]
    }))
    .expect("valid latency snapshot fixture");

    let presets = vec![
        make_preset(0, "é".repeat(150_000)),
        make_preset(1, "p".repeat(250_000)),
    ];
    let manual_nodes = (0..6)
        .map(|index| make_manual_node(format!("{index}:{}", "m".repeat(300_000))))
        .collect();
    let mut subscription = Subscription::new_from_url("mixed", "https://example.com/mixed");
    subscription
        .nodes
        .push(make_subscription_node("sub-0".into()));
    subscription
        .nodes
        .push(make_subscription_node("sub-1".into()));

    let snapshot = WorkspaceSnapshot {
        revision: 77,
        settings,
        routing_rules,
        presets,
        subscriptions: vec![subscription],
        manual_nodes,
        latency,
        load_errors: vec![
            CollectionLoadError {
                collection: Collection::ManualNodes,
                message: "custom nodes file is corrupt".into(),
            },
            CollectionLoadError {
                collection: Collection::RoutingRules,
                message: "routing rules file is corrupt".into(),
            },
        ],
    };

    let parts = split_snapshot(&snapshot).unwrap();
    let core_parts = parts
        .iter()
        .filter(|part| matches!(&part.body, SnapshotBody::Core { .. }))
        .count();
    assert!(core_parts > 1, "expected aggregate core data to split");

    let mut assembler = SnapshotAssembler::new();
    for part in &parts {
        let frame = Frame::Event(Event::SnapshotPart {
            revision: part.revision,
            part_index: part.part_index,
            part_count: part.part_count,
            body: part.body.clone(),
        });
        let bytes = encode_frame(&frame).unwrap();
        assert!(bytes.len() <= MAX_FRAME_BYTES);
        let raw = decode_raw_frame(&bytes).unwrap();
        let Frame::Event(event) = raw.into_frame().unwrap() else {
            panic!("expected snapshot part event frame");
        };
        assert!(assembler.apply_event(&event).unwrap().is_none());
    }
    let commit = Frame::Event(Event::SnapshotCommit { revision: 77 });
    let commit_bytes = encode_frame(&commit).unwrap();
    let raw = decode_raw_frame(&commit_bytes).unwrap();
    let Frame::Event(commit) = raw.into_frame().unwrap() else {
        panic!("expected snapshot commit event frame");
    };
    let rebuilt = assembler
        .apply_event(&commit)
        .unwrap()
        .expect("complete snapshot");
    assert_eq!(rebuilt.revision, snapshot.revision);
    assert_eq!(rebuilt.settings, snapshot.settings);
    assert_eq!(rebuilt.routing_rules, snapshot.routing_rules);
    assert_eq!(
        serde_json::to_value(&rebuilt.presets).unwrap(),
        serde_json::to_value(&snapshot.presets).unwrap()
    );
    assert_eq!(rebuilt.manual_nodes, snapshot.manual_nodes);
    assert_eq!(rebuilt.subscriptions, snapshot.subscriptions);
    assert_eq!(rebuilt.latency, snapshot.latency);
    assert_eq!(rebuilt.load_errors, snapshot.load_errors);
    assert_eq!(
        serde_json::to_value(&rebuilt).unwrap(),
        serde_json::to_value(&snapshot).unwrap()
    );

    let mut legacy = serde_json::to_value(&snapshot).unwrap();
    legacy.as_object_mut().unwrap().remove("load_errors");
    let legacy: WorkspaceSnapshot = serde_json::from_value(legacy).unwrap();
    assert!(legacy.load_errors.is_empty());

    let mut huge_subscription = Subscription::new_from_url("huge", "https://example.com/huge");
    huge_subscription
        .nodes
        .push(make_subscription_node("x".repeat(MAX_FRAME_BYTES + 1024)));
    let oversized_subscription = WorkspaceSnapshot {
        revision: 78,
        settings: AppSettings::default(),
        routing_rules: RoutingRuleSet::default(),
        presets: Vec::new(),
        subscriptions: vec![huge_subscription],
        manual_nodes: Vec::new(),
        latency: Default::default(),
        load_errors: Vec::new(),
    };
    assert!(matches!(
        split_snapshot(&oversized_subscription),
        Err(ProtocolError::PayloadTooLarge {
            limit: MAX_FRAME_BYTES
        })
    ));
}
