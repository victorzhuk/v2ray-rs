use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf, duplex};
use v2ray_rs_core::models::{AppSettings, RoutingRuleSet, Subscription, SubscriptionNode};
use v2ray_rs_core::persistence::RuntimeMode;
use v2ray_rs_protocol::{
    ClientConnection, Collection, CollectionLoadError, DirectoryIdentity, ErrorBody, ErrorCode,
    Event, ExpectedIdentity, Frame, FrameReader, FrameWriter, HealthView, HelloRequest,
    HelloResponse, HelperAccess, LaunchedSession, LogBatch, MAX_FRAME_BYTES, MAX_LOG_BATCH_BYTES,
    Method, MutationResult, PrivilegesReport, ProcessState, ProtocolError, RawFrame, Request,
    RequestDecodeError, Response, SessionStatus, SnapshotAssembler, SnapshotBody, SocketDiscovery,
    SubscribeResult, SubscriptionImportResult, Success, WorkspaceSnapshot, decode_raw_frame,
    encode_frame, resolve_socket, split_log_batch, split_snapshot, verify_identity,
};

fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut future = Box::pin(future);
    match future.as_mut().poll(&mut cx) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("test future unexpectedly pending"),
    }
}

struct EndlessStream;

impl AsyncRead for EndlessStream {
    fn poll_read(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let unfilled = buf.initialize_unfilled();
        unfilled.fill(b'x');
        let len = unfilled.len();
        buf.advance(len);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for EndlessStream {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

fn assert_oversize_is_terminal(
    trigger: impl FnOnce(&mut ClientConnection<EndlessStream>) -> Result<(), ProtocolError>,
) {
    let mut client = ClientConnection::new(EndlessStream);
    let first = trigger(&mut client).unwrap_err();
    assert!(matches!(
        first,
        ProtocolError::PayloadTooLarge {
            limit: MAX_FRAME_BYTES
        }
    ));
    let errors = [
        block_on(client.read_raw()).map(|_| ()).unwrap_err(),
        block_on(client.read_event()).map(|_| ()).unwrap_err(),
        block_on(client.read_log()).map(|_| ()).unwrap_err(),
        block_on(client.call(Method::DaemonStatus))
            .map(|_| ())
            .unwrap_err(),
        block_on(client.hello(HelloRequest::new("client", Vec::new())))
            .map(|_| ())
            .unwrap_err(),
    ];
    for error in errors {
        assert!(
            matches!(
                error,
                ProtocolError::PayloadTooLarge {
                    limit: MAX_FRAME_BYTES
                }
            ),
            "unexpected error after oversize: {error}"
        );
    }
}

fn make_node(remark: String) -> SubscriptionNode {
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

fn make_snapshot() -> WorkspaceSnapshot {
    let mut big = Subscription::new_from_url("big", "https://example.com/big");
    for _ in 0..80 {
        big.nodes.push(make_node("x".repeat(80_000)));
    }
    let mut small = Subscription::new_from_url("small", "https://example.com/small");
    for i in 0..300 {
        small.nodes.push(make_node(format!("node-{i}")));
    }
    let empty = Subscription::new_from_url("empty", "https://example.com/empty");
    WorkspaceSnapshot {
        revision: 42,
        settings: AppSettings::default(),
        routing_rules: RoutingRuleSet::default(),
        presets: Vec::new(),
        subscriptions: vec![big, small, empty],
        manual_nodes: Vec::new(),
        latency: Default::default(),
        load_errors: Vec::new(),
    }
}

#[test]
fn requests_and_responses_round_trip_and_decode_in_two_phases() {
    let methods = [
        Method::Hello(HelloRequest::new("client", vec!["logs".into()])),
        Method::Subscribe {
            events: true,
            logs: false,
        },
        Method::Unsubscribe,
        Method::SubscriptionRefresh {
            id: "sub-id".into(),
        },
        Method::ManualNodeImport {
            uri: "vless://uuid@example.com:443".into(),
            remark: Some("imported".into()),
        },
        Method::Connect { target: None },
        Method::DaemonStatus,
    ];
    for (idx, method) in methods.into_iter().enumerate() {
        let id = idx as u64 + 1;
        let expected_name = method.name();
        let request = Request::new(id, method);
        let bytes = encode_frame(&Frame::Request(request)).unwrap();
        assert_eq!(*bytes.last().unwrap(), b'\n');
        let raw = decode_raw_frame(&bytes).unwrap();
        let header = match &raw {
            RawFrame::Request(request) => request.header(),
            _ => panic!("expected request frame"),
        };
        assert_eq!(header.id, id);
        assert_eq!(header.method, expected_name);
        let decoded = match raw {
            RawFrame::Request(request) => request.decode().unwrap(),
            _ => unreachable!(),
        };
        assert_eq!(decoded.method_name(), expected_name);
    }

    let unknown = br#"{"type":"request","id":9,"method":"bogus","params":null}"#;
    let err = decode_raw_frame(unknown).unwrap().into_frame().unwrap_err();
    assert!(matches!(
        err,
        ProtocolError::UnknownMethod(RequestDecodeError::UnknownMethod { id: 9, .. })
    ));

    let invalid =
        br#"{"type":"request","id":10,"method":"subscribe","params":{"events":"yes","logs":true}}"#;
    let err = decode_raw_frame(invalid).unwrap().into_frame().unwrap_err();
    assert!(matches!(
        err,
        ProtocolError::UnknownMethod(RequestDecodeError::InvalidParams { id: 10, .. })
    ));

    let success = Success::Subscribe(SubscribeResult {
        events: true,
        logs: false,
    });
    let response = Response::success(7, success).unwrap();
    let bytes = encode_frame(&Frame::Response(response)).unwrap();
    let raw = decode_raw_frame(&bytes).unwrap();
    let response = match raw {
        RawFrame::Response(response) => response,
        _ => panic!("expected response frame"),
    };
    let decoded: SubscribeResult = response.decode("subscribe").unwrap();
    assert_eq!(
        decoded,
        SubscribeResult {
            events: true,
            logs: false
        }
    );
    assert!(matches!(
        response.decode::<SubscribeResult>("daemon_status"),
        Err(ProtocolError::MethodMismatch { .. })
    ));

    let error_response = Response::error(
        8,
        Some("daemon_status".into()),
        ErrorBody::settings_conflict(json!({"language": "en"}), 12),
    );
    let err = error_response
        .decode::<SubscribeResult>("daemon_status")
        .unwrap_err();
    match err {
        ProtocolError::Remote(body) => {
            assert_eq!(body.code, ErrorCode::SettingsConflict);
            assert_eq!(body.details["revision"], 12);
            assert_eq!(body.details["settings"]["language"], "en");
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn subscription_update_requires_expected_revision_on_the_wire() {
    let subscription = Subscription::new_from_url("sub", "https://example.invalid/sub");
    let request = Request::new(
        18,
        Method::SubscriptionUpdate {
            subscription: subscription.clone(),
            expected: 7,
        },
    );
    let bytes = encode_frame(&Frame::Request(request)).unwrap();
    let RawFrame::Request(raw) = decode_raw_frame(&bytes).unwrap() else {
        panic!("expected request frame");
    };
    let Method::SubscriptionUpdate {
        subscription: decoded,
        expected,
    } = raw.decode().unwrap().method
    else {
        panic!("expected subscription_update method");
    };
    assert_eq!(expected, 7);
    assert_eq!(decoded, subscription);

    let missing = json!({
        "type": "request",
        "id": 19,
        "method": "subscription_update",
        "params": {"subscription": subscription},
    });
    let err = decode_raw_frame(missing.to_string().as_bytes())
        .unwrap()
        .into_frame()
        .unwrap_err();
    assert!(matches!(
        err,
        ProtocolError::UnknownMethod(RequestDecodeError::InvalidParams { id: 19, .. })
    ));
}

#[test]
fn frame_bounds_include_newline_and_log_batches_split_with_dropped_count() {
    let base = encode_frame(&Frame::Event(Event::Advisory {
        message: String::new(),
        subscription_id: None,
    }))
    .unwrap();
    let ok_len = MAX_FRAME_BYTES - base.len();
    let ok = Frame::Event(Event::Advisory {
        message: "a".repeat(ok_len),
        subscription_id: None,
    });
    let bytes = encode_frame(&ok).unwrap();
    assert_eq!(bytes.len(), MAX_FRAME_BYTES);
    let decoded = decode_raw_frame(&bytes).unwrap();
    assert!(matches!(decoded, RawFrame::Event(Event::Advisory { .. })));

    let too_big = Frame::Event(Event::Advisory {
        message: "a".repeat(ok_len + 1),
        subscription_id: None,
    });
    assert!(matches!(
        encode_frame(&too_big),
        Err(ProtocolError::PayloadTooLarge {
            limit: MAX_FRAME_BYTES
        })
    ));

    let mut truncated = bytes.clone();
    truncated.pop();
    truncated.extend_from_slice(b"a\n");
    let mut reader = FrameReader::new(truncated.as_slice());
    assert!(matches!(
        block_on(reader.read_raw()),
        Err(ProtocolError::PayloadTooLarge {
            limit: MAX_FRAME_BYTES
        })
    ));

    let mut writer = FrameWriter::new(Vec::new());
    assert!(matches!(
        block_on(writer.write_frame(&too_big)),
        Err(ProtocolError::PayloadTooLarge { .. })
    ));
    assert!(writer.get_ref().is_empty());

    let log_base = encode_frame(&Frame::Log(LogBatch::new(5, Vec::new(), 7))).unwrap();
    let max_line_len = MAX_LOG_BATCH_BYTES - log_base.len() - 2;
    let at_limit = LogBatch::new(5, vec!["b".repeat(max_line_len)], 7);
    let encoded = encode_frame(&Frame::Log(at_limit.clone())).unwrap();
    assert_eq!(encoded.len(), MAX_LOG_BATCH_BYTES);
    assert!(matches!(
        encode_frame(&Frame::Log(LogBatch::new(
            5,
            vec!["b".repeat(max_line_len + 1)],
            7
        ))),
        Err(ProtocolError::PayloadTooLarge {
            limit: MAX_LOG_BATCH_BYTES
        })
    ));
    let mut log_reader = FrameReader::new(encoded.as_slice());
    assert!(matches!(
        block_on(log_reader.read_raw()),
        Ok(Some(RawFrame::Log(_)))
    ));

    let mut lines: Vec<String> = (0..2000)
        .map(|i| format!("{i:04}:{}", "z".repeat(96)))
        .collect();
    let original = lines.clone();
    let batch = LogBatch::new(9, std::mem::take(&mut lines), 7);
    assert!(encode_frame(&Frame::Log(batch.clone())).is_err());
    let chunks = split_log_batch(batch).unwrap();
    assert!(chunks.len() > 1);
    assert_eq!(chunks[0].dropped, 7);
    assert!(chunks[1..].iter().all(|chunk| chunk.dropped == 0));
    let mut joined = Vec::new();
    for chunk in chunks {
        assert!(encode_frame(&Frame::Log(chunk.clone())).unwrap().len() <= MAX_LOG_BATCH_BYTES);
        joined.extend(chunk.lines);
    }
    assert_eq!(joined, original);
}

#[test]
fn snapshots_split_into_bounded_parts_and_require_complete_same_revision() {
    let snapshot = make_snapshot();
    let parts = split_snapshot(&snapshot).unwrap();
    assert!(parts.len() > 1);

    let mut small_chunk_max = 0usize;
    for part in &parts {
        let event = Event::SnapshotPart {
            revision: part.revision,
            part_index: part.part_index,
            part_count: part.part_count,
            body: part.body.clone(),
        };
        let bytes = encode_frame(&Frame::Event(event)).unwrap();
        assert!(bytes.len() <= MAX_FRAME_BYTES);
        if let SnapshotBody::Subscription { subscription, .. } = &part.body
            && subscription.name == "small"
        {
            assert!(subscription.nodes.len() <= 256);
            small_chunk_max = small_chunk_max.max(subscription.nodes.len());
        }
    }
    assert!(small_chunk_max > 0);

    let mut assembler = SnapshotAssembler::new();
    for part in &parts {
        let event = Event::SnapshotPart {
            revision: part.revision,
            part_index: part.part_index,
            part_count: part.part_count,
            body: part.body.clone(),
        };
        assert!(assembler.apply_event(&event).unwrap().is_none());
    }
    let rebuilt = assembler
        .apply_event(&Event::SnapshotCommit { revision: 42 })
        .unwrap()
        .expect("complete snapshot");
    assert_eq!(rebuilt.revision, 42);
    assert_eq!(rebuilt.subscriptions.len(), 3);
    assert_eq!(rebuilt.subscriptions[0].nodes.len(), 80);
    assert_eq!(rebuilt.subscriptions[1].nodes.len(), 300);
    assert_eq!(rebuilt.subscriptions[2].nodes.len(), 0);

    let mut lossy = SnapshotAssembler::new();
    for (idx, part) in parts.iter().enumerate() {
        if idx == 1 {
            continue;
        }
        let event = Event::SnapshotPart {
            revision: part.revision,
            part_index: part.part_index,
            part_count: part.part_count,
            body: part.body.clone(),
        };
        assert!(lossy.apply_event(&event).unwrap().is_none());
    }
    assert!(
        lossy
            .apply_event(&Event::SnapshotCommit { revision: 42 })
            .unwrap()
            .is_none()
    );

    let mut mixed = SnapshotAssembler::new();
    let first = &parts[0];
    mixed
        .push_part(v2ray_rs_protocol::SnapshotPart {
            revision: 42,
            part_index: first.part_index,
            part_count: first.part_count,
            body: first.body.clone(),
        })
        .unwrap();
    let err = mixed
        .push_part(v2ray_rs_protocol::SnapshotPart {
            revision: 43,
            part_index: parts[1].part_index,
            part_count: parts[1].part_count,
            body: parts[1].body.clone(),
        })
        .unwrap_err();
    assert!(matches!(
        err,
        ProtocolError::MixedSnapshotRevision {
            expected: 42,
            got: 43
        }
    ));

    let mut huge = Subscription::new_from_url("huge", "https://example.com/huge");
    huge.nodes
        .push(make_node("q".repeat(MAX_FRAME_BYTES + 1024)));
    let oversized = WorkspaceSnapshot {
        revision: 1,
        settings: AppSettings::default(),
        routing_rules: RoutingRuleSet::default(),
        presets: Vec::new(),
        subscriptions: vec![huge],
        manual_nodes: Vec::new(),
        latency: Default::default(),
        load_errors: Vec::new(),
    };
    assert!(matches!(
        split_snapshot(&oversized),
        Err(ProtocolError::PayloadTooLarge {
            limit: MAX_FRAME_BYTES
        })
    ));
}

#[test]
fn collection_reset_and_privilege_grant_round_trip_on_the_wire() {
    let raw = decode_raw_frame(
        br#"{"type":"request","id":3,"method":"collection_reset","params":{"collection":"routing_rules"}}"#,
    )
    .unwrap();
    let RawFrame::Request(request) = raw else {
        panic!("expected request frame");
    };
    assert_eq!(request.method, "collection_reset");
    let decoded = request.decode().unwrap();
    assert!(matches!(
        decoded.method,
        Method::CollectionReset {
            collection: Collection::RoutingRules
        }
    ));
    assert_eq!(decoded.method_name(), "collection_reset");

    let response =
        Response::success(3, Success::CollectionReset(MutationResult { revision: 9 })).unwrap();
    let bytes = encode_frame(&Frame::Response(response)).unwrap();
    let RawFrame::Response(response) = decode_raw_frame(&bytes).unwrap() else {
        panic!("expected response frame");
    };
    assert_eq!(response.method.as_deref(), Some("collection_reset"));
    assert_eq!(response.result.as_ref().unwrap()["revision"], json!(9));
    let reset: MutationResult = response.decode("collection_reset").unwrap();
    assert_eq!(reset.revision, 9);

    let raw = decode_raw_frame(br#"{"type":"request","id":4,"method":"privilege_grant"}"#).unwrap();
    let RawFrame::Request(request) = raw else {
        panic!("expected request frame");
    };
    let decoded = request.decode().unwrap();
    assert!(matches!(decoded.method, Method::PrivilegeGrant));
    assert_eq!(decoded.method_name(), "privilege_grant");

    let report = PrivilegesReport {
        helper: HelperAccess::Ready,
        helper_path: PathBuf::from("/usr/bin/v2ray-rs-netctl"),
        antidpi_path: PathBuf::from("/usr/bin/v2ray-rs-antidpi"),
        antidpi_access: HelperAccess::Permissions,
        antidpi_caps: true,
        antidpi_caps_error: None,
        net_admin: true,
        net_admin_error: None,
        backend_net_admin: false,
        backend_net_admin_error: Some("getcap could not read backend".to_string()),
        grant_eligible: true,
        host_ipv6: false,
        helper_stale: true,
        antidpi_stale: false,
        relocation_required: true,
        bypass_wrapper_on_disk: true,
        bypass_user_exists: true,
    };
    let response = Response::success(4, Success::PrivilegeGrant(report.clone())).unwrap();
    let bytes = encode_frame(&Frame::Response(response)).unwrap();
    let RawFrame::Response(response) = decode_raw_frame(&bytes).unwrap() else {
        panic!("expected response frame");
    };
    assert_eq!(response.method.as_deref(), Some("privilege_grant"));
    let decoded: PrivilegesReport = response.decode("privilege_grant").unwrap();
    assert_eq!(decoded, report);
}

#[test]
fn legacy_privileges_report_and_session_status_default_new_fields() {
    let legacy: PrivilegesReport = serde_json::from_value(json!({
        "helper": {"state": "missing"},
        "helper_path": "/usr/bin/v2ray-rs-netctl",
        "antidpi_path": "/usr/bin/v2ray-rs-antidpi",
        "antidpi_caps": false,
        "net_admin": false,
        "grant_eligible": false,
        "host_ipv6": true
    }))
    .unwrap();
    assert_eq!(legacy.antidpi_access, HelperAccess::Missing);
    assert_eq!(legacy.antidpi_caps_error, None);
    assert_eq!(legacy.net_admin_error, None);
    assert!(!legacy.backend_net_admin);
    assert_eq!(legacy.backend_net_admin_error, None);
    assert!(!legacy.helper_stale);
    assert!(!legacy.antidpi_stale);
    assert!(!legacy.relocation_required);
    assert!(!legacy.bypass_wrapper_on_disk);
    assert!(!legacy.bypass_user_exists);
    assert!(legacy.host_ipv6);

    let legacy_status: SessionStatus = serde_json::from_value(json!({
        "generation": 1,
        "state": {"state": "running"}
    }))
    .unwrap();
    assert_eq!(legacy_status.launched, None);

    let launched = SessionStatus {
        generation: 1,
        state: ProcessState::Running,
        metadata: None,
        health: None,
        launched: Some(LaunchedSession {
            tun_enabled: true,
            diverges: true,
        }),
    };
    let encoded = serde_json::to_value(&launched).unwrap();
    let decoded: SessionStatus = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, launched);
}

#[test]
fn collection_load_errors_are_optional_on_the_wire() {
    let snapshot = make_snapshot();
    let mut value = serde_json::to_value(&snapshot).unwrap();
    value.as_object_mut().unwrap().remove("load_errors");
    let legacy: WorkspaceSnapshot = serde_json::from_value(value).unwrap();
    assert!(legacy.load_errors.is_empty());

    let with_errors = WorkspaceSnapshot {
        load_errors: vec![CollectionLoadError {
            collection: Collection::Subscriptions,
            message: "corrupt subscriptions".into(),
        }],
        ..snapshot
    };
    let value = serde_json::to_value(&with_errors).unwrap();
    let decoded: WorkspaceSnapshot = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.load_errors, with_errors.load_errors);
}

#[test]
fn response_preserves_explicit_null_result_and_rejects_missing_result() {
    let explicit =
        decode_raw_frame(br#"{"type":"response","id":7,"method":"unsubscribe","result":null}"#)
            .unwrap();
    let response = match explicit {
        RawFrame::Response(response) => response,
        _ => panic!("expected response frame"),
    };
    assert_eq!(response.result, Some(Value::Null));
    response.decode::<()>("unsubscribe").unwrap();

    let encoded = encode_frame(&Frame::Response(response)).unwrap();
    let round_trip = match decode_raw_frame(&encoded).unwrap() {
        RawFrame::Response(response) => response,
        _ => panic!("expected response frame"),
    };
    assert_eq!(round_trip.result, Some(Value::Null));
    round_trip.decode::<()>("unsubscribe").unwrap();

    let missing =
        decode_raw_frame(br#"{"type":"response","id":7,"method":"unsubscribe"}"#).unwrap();
    let response = match missing {
        RawFrame::Response(response) => response,
        _ => panic!("expected response frame"),
    };
    assert_eq!(response.result, None);
    assert!(matches!(
        response.decode::<()>("unsubscribe"),
        Err(ProtocolError::MalformedResponse(_))
    ));
}

#[test]
fn discovery_prefers_explicit_then_env_then_active_system_socket() {
    let dir = std::env::temp_dir().join(format!(
        "v2ray-rs-protocol-discovery-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let system = dir.join("system.sock");
    std::fs::write(&system, b"").unwrap();
    let user = PathBuf::from("/tmp/user-runtime/v2ray-rsd.sock");
    let explicit = PathBuf::from("/tmp/explicit.sock");
    let base = SocketDiscovery {
        explicit: None,
        env: None,
        system_socket: system.clone(),
        production_profile: true,
        directory_overrides: false,
        user_socket: user.clone(),
    };

    let mut with_explicit = base.clone();
    with_explicit.explicit = Some(explicit.clone());
    with_explicit.env = Some("/tmp/env.sock".into());
    assert_eq!(resolve_socket(&with_explicit), explicit);

    let mut with_env = base.clone();
    with_env.env = Some("/tmp/env.sock".into());
    assert_eq!(resolve_socket(&with_env), PathBuf::from("/tmp/env.sock"));

    assert_eq!(resolve_socket(&base), system);

    let mut empty_env = base.clone();
    empty_env.env = Some("".into());
    assert_eq!(resolve_socket(&empty_env), system);

    let mut dev = base.clone();
    dev.production_profile = false;
    assert_eq!(resolve_socket(&dev), user);

    let mut overrides = base.clone();
    overrides.directory_overrides = true;
    assert_eq!(resolve_socket(&overrides), user);

    let mut missing = base.clone();
    missing.system_socket = dir.join("absent.sock");
    assert_eq!(resolve_socket(&missing), user);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn discovery_retains_system_socket_when_presence_check_is_denied() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!(
        "v2ray-rs-protocol-discovery-denied-{}",
        std::process::id()
    ));
    let locked = dir.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    let system = locked.join("system.sock");
    std::fs::write(&system, b"").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let user = PathBuf::from("/tmp/user-runtime/v2ray-rsd.sock");
    let result = resolve_socket(&SocketDiscovery {
        explicit: None,
        env: None,
        system_socket: system.clone(),
        production_profile: true,
        directory_overrides: false,
        user_socket: user,
    });
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(result, system);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hello_version_and_identity_checks_and_client_event_demux() {
    let request = HelloRequest::new("client", vec!["logs".into()]);
    assert!(request.validate_version().is_ok());
    let mut wrong = request.clone();
    wrong.protocol_version = 1;
    let error = wrong.validate_version().unwrap_err();
    assert_eq!(error.code, ErrorCode::VersionMismatch);
    assert_eq!(error.details["supported"], json!([2]));

    let directories = DirectoryIdentity {
        config_dir: PathBuf::from("/tmp/cfg"),
        data_dir: PathBuf::from("/tmp/data"),
        cache_dir: PathBuf::from("/tmp/cache"),
        runtime_dir: PathBuf::from("/tmp/run"),
        state_dir: PathBuf::from("/tmp/state"),
    };
    let hello = HelloResponse {
        server_version: "0.23.1".into(),
        protocol_version: 2,
        capabilities: vec!["logs".into()],
        runtime_mode: RuntimeMode::User,
        profile: "default".into(),
        directories: Some(directories.clone()),
        daemon_uid: 1000,
    };
    let expected = ExpectedIdentity {
        runtime_mode: RuntimeMode::User,
        profile: "default".into(),
        directories: Some(directories.clone()),
    };
    assert!(verify_identity(&hello, &expected).is_ok());
    let mut other = expected.clone();
    other.profile = "dev".into();
    assert!(matches!(
        verify_identity(&hello, &other),
        Err(ProtocolError::IdentityMismatch(_))
    ));
    let mut mode = expected.clone();
    mode.runtime_mode = RuntimeMode::System;
    mode.directories = None;
    assert!(matches!(
        verify_identity(&hello, &mode),
        Err(ProtocolError::IdentityMismatch(_))
    ));
    let mut other_directories = directories.clone();
    other_directories.state_dir = PathBuf::from("/tmp/other-state");
    let changed = HelloResponse {
        directories: Some(other_directories),
        ..hello.clone()
    };
    assert!(matches!(
        verify_identity(&changed, &expected),
        Err(ProtocolError::IdentityMismatch(message)) if message.contains("directory")
    ));

    let (mut server, client_stream) = duplex(1024 * 1024);
    let mut preload = Vec::new();
    preload.extend(
        encode_frame(&Frame::Event(Event::Advisory {
            message: "notice".into(),
            subscription_id: None,
        }))
        .unwrap(),
    );
    preload.extend(encode_frame(&Frame::Log(LogBatch::new(3, vec!["line".into()], 1))).unwrap());
    let response = Response::success(
        1,
        Success::Subscribe(SubscribeResult {
            events: true,
            logs: false,
        }),
    )
    .unwrap();
    preload.extend(encode_frame(&Frame::Response(response)).unwrap());
    block_on(server.write_all(&preload)).unwrap();

    let mut client = ClientConnection::new(client_stream);
    let response = block_on(client.call(Method::Subscribe {
        events: true,
        logs: false,
    }))
    .unwrap();
    let result: SubscribeResult = response.decode("subscribe").unwrap();
    assert!(result.events);
    let event = block_on(client.read_event()).unwrap();
    match event {
        Event::Advisory { message, .. } => assert_eq!(message, "notice"),
        other => panic!("unexpected event: {other:?}"),
    }
    let log = block_on(client.read_log()).unwrap();
    assert_eq!(log.generation, 3);
    assert_eq!(log.lines, vec!["line".to_string()]);
    assert_eq!(log.dropped, 1);

    let (mut server, client_stream) = duplex(1024 * 1024);
    let hello_response = Response::success(1, Success::Hello(hello.clone())).unwrap();
    let bytes = encode_frame(&Frame::Response(hello_response)).unwrap();
    block_on(server.write_all(&bytes)).unwrap();
    let mut client = ClientConnection::new(client_stream);
    let negotiated = block_on(client.hello(request)).unwrap();
    assert_eq!(negotiated.runtime_mode, RuntimeMode::User);
    assert_eq!(negotiated.profile, "default");
}

#[test]
fn hello_rejects_versions_inconsistent_with_offered_or_supported() {
    for (offered, returned) in [(1u32, 1u32), (1, 2), (2, 1), (2, 3), (3, 2), (3, 3)] {
        let mut request = HelloRequest::new("client", vec!["logs".into()]);
        request.protocol_version = offered;
        let response = HelloResponse {
            server_version: "0.23.1".into(),
            protocol_version: returned,
            capabilities: vec!["logs".into()],
            runtime_mode: RuntimeMode::User,
            profile: "default".into(),
            directories: None,
            daemon_uid: 1000,
        };
        let (mut server, client_stream) = duplex(1024 * 1024);
        let frame = Response::success(1, Success::Hello(response)).unwrap();
        let bytes = encode_frame(&Frame::Response(frame)).unwrap();
        block_on(server.write_all(&bytes)).unwrap();
        let mut client = ClientConnection::new(client_stream);
        let error = block_on(client.hello(request)).unwrap_err();
        match error {
            ProtocolError::Remote(body) => {
                assert_eq!(body.code, ErrorCode::VersionMismatch);
                assert_eq!(body.details["supported"], json!([2]));
            }
            other => panic!("unexpected error for {offered}->{returned}: {other}"),
        }
    }
}

#[test]
fn oversize_frame_is_terminal_across_read_paths() {
    assert_oversize_is_terminal(|client| block_on(client.read_raw()).map(|_| ()));
    assert_oversize_is_terminal(|client| block_on(client.read_event()).map(|_| ()));
    assert_oversize_is_terminal(|client| block_on(client.read_log()).map(|_| ()));
    assert_oversize_is_terminal(|client| block_on(client.call(Method::DaemonStatus)).map(|_| ()));
    assert_oversize_is_terminal(|client| {
        block_on(client.hello(HelloRequest::new("client", Vec::new()))).map(|_| ())
    });
}

#[test]
fn opposite_lane_log_flood_evicts_oldest_and_reports_exact_dropped() {
    let (mut server, client_stream) = duplex(1024 * 1024);
    let mut preload = Vec::new();
    for index in 0u64..70 {
        let batch = LogBatch::new(
            5,
            vec![format!("line-{index}"), format!("line-{index}-b")],
            index,
        );
        preload.extend(encode_frame(&Frame::Log(batch)).unwrap());
    }
    preload.extend(
        encode_frame(&Frame::Event(Event::Advisory {
            message: "notice".into(),
            subscription_id: None,
        }))
        .unwrap(),
    );
    block_on(server.write_all(&preload)).unwrap();

    let mut client = ClientConnection::new(client_stream);
    let event = block_on(client.read_event()).unwrap();
    match event {
        Event::Advisory { message, .. } => assert_eq!(message, "notice"),
        other => panic!("unexpected event: {other:?}"),
    }
    let mut evicted = 0u64;
    for index in 0u64..6 {
        evicted += 2 + index;
    }
    let first = block_on(client.read_log()).unwrap();
    assert_eq!(
        first.lines,
        vec!["line-6".to_string(), "line-6-b".to_string()]
    );
    assert_eq!(first.dropped, 6 + evicted);
    for index in 7u64..70 {
        let batch = block_on(client.read_log()).unwrap();
        assert_eq!(batch.lines[0], format!("line-{index}"));
        assert_eq!(batch.dropped, index);
    }
}

#[test]
fn opposite_lane_event_flood_fails_terminally_without_dropping_control() {
    let (mut server, client_stream) = duplex(1024 * 1024);
    let mut preload = Vec::new();
    for index in 0..257u64 {
        preload.extend(
            encode_frame(&Frame::Event(Event::Advisory {
                message: format!("event-{index}"),
                subscription_id: None,
            }))
            .unwrap(),
        );
    }
    preload.extend(encode_frame(&Frame::Log(LogBatch::new(5, vec!["line".into()], 0))).unwrap());
    block_on(server.write_all(&preload)).unwrap();

    let mut client = ClientConnection::new(client_stream);
    let first = block_on(client.read_log()).unwrap_err();
    assert!(
        matches!(&first, ProtocolError::MalformedFrame(message) if message.contains("event buffer overflowed"))
    );
    let second = block_on(client.read_event()).unwrap_err();
    assert!(matches!(second, ProtocolError::MalformedFrame(_)));
    assert_eq!(second.to_string(), first.to_string());
}

#[test]
fn session_status_health_is_optional_on_the_wire() {
    let legacy: SessionStatus = serde_json::from_value(json!({
        "generation": 0,
        "state": {"state": "stopped"},
        "metadata": null
    }))
    .unwrap();
    assert_eq!(legacy.health, None);
    assert_eq!(legacy.launched, None);
    assert_eq!(legacy, SessionStatus::default());

    let with_health: SessionStatus = serde_json::from_value(json!({
        "generation": 4,
        "state": {"state": "running"},
        "metadata": null,
        "health": {"healthy": false, "detail": "probe timed out"}
    }))
    .unwrap();
    assert_eq!(
        with_health.health,
        Some(HealthView {
            healthy: false,
            detail: Some("probe timed out".into()),
        })
    );
    let encoded = serde_json::to_value(&with_health).unwrap();
    let decoded: SessionStatus = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, with_health);
    assert_eq!(decoded.state, ProcessState::Running);
}

#[test]
fn parity_extension_methods_and_results_round_trip_on_the_wire() {
    let cases = [
        (
            r#"{"type":"request","id":10,"method":"subscriptions_move","params":{"source_id":"a","target_id":"b","expected":7}}"#,
            "subscriptions_move",
        ),
        (
            r#"{"type":"request","id":11,"method":"subscription_node_move","params":{"subscription_id":"a","source_id":"b","target_id":"c","expected":8}}"#,
            "subscription_node_move",
        ),
        (
            r#"{"type":"request","id":12,"method":"manual_nodes_move","params":{"source_id":"a","target_id":"b","expected":9}}"#,
            "manual_nodes_move",
        ),
        (
            r#"{"type":"request","id":13,"method":"samples_clear","params":{"node_ref":{"type":"manual","node_id":"550e8400-e29b-41d4-a716-446655440000"}}}"#,
            "samples_clear",
        ),
        (
            r#"{"type":"request","id":14,"method":"subscription_import","params":{"name":"sub","content":"[]"}}"#,
            "subscription_import",
        ),
        (
            r#"{"type":"request","id":15,"method":"manual_node_replace_uri","params":{"id":"550e8400-e29b-41d4-a716-446655440000","uri":"vless://u@example.com:443"}}"#,
            "manual_node_replace_uri",
        ),
        (
            r#"{"type":"request","id":16,"method":"session_discard_changes","params":{"expected":7}}"#,
            "session_discard_changes",
        ),
    ];
    for (raw, expected_name) in cases {
        let RawFrame::Request(request) = decode_raw_frame(raw.as_bytes()).unwrap() else {
            panic!("expected request frame");
        };
        assert_eq!(request.method, expected_name);
        let decoded = request.decode().unwrap();
        assert_eq!(decoded.method_name(), expected_name);
    }

    let RawFrame::Request(bare_discard) =
        decode_raw_frame(br#"{"type":"request","id":17,"method":"session_discard_changes"}"#)
            .unwrap()
    else {
        panic!("expected request frame");
    };
    assert!(bare_discard.decode().is_err());

    let imported = SubscriptionImportResult {
        revision: 11,
        id: "550e8400-e29b-41d4-a716-446655440000".into(),
        node_count: 3,
    };
    let response = Response::success(18, Success::SubscriptionImport(imported.clone())).unwrap();
    let bytes = encode_frame(&Frame::Response(response)).unwrap();
    let RawFrame::Response(response) = decode_raw_frame(&bytes).unwrap() else {
        panic!("expected response frame");
    };
    assert_eq!(response.method.as_deref(), Some("subscription_import"));
    assert_eq!(response.result.as_ref().unwrap()["node_count"], json!(3));
    let decoded: SubscriptionImportResult = response.decode("subscription_import").unwrap();
    assert_eq!(decoded, imported);

    for (id, revision, success, name) in [
        (
            19,
            12,
            Success::SessionDiscardChanges(MutationResult { revision: 12 }),
            "session_discard_changes",
        ),
        (
            20,
            13,
            Success::ManualNodeReplaceUri(MutationResult { revision: 13 }),
            "manual_node_replace_uri",
        ),
    ] {
        let response = Response::success(id, success).unwrap();
        let bytes = encode_frame(&Frame::Response(response)).unwrap();
        let RawFrame::Response(response) = decode_raw_frame(&bytes).unwrap() else {
            panic!("expected response frame");
        };
        assert_eq!(response.method.as_deref(), Some(name));
        let decoded: MutationResult = response.decode(name).unwrap();
        assert_eq!(decoded.revision, revision);
    }
}
