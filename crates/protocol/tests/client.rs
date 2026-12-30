use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::Duration;

use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{UnixListener, UnixStream};
use v2ray_rs_protocol::{
    ClientError, DaemonClient, DirectoryIdentity, ErrorBody, Event, ExpectedIdentity, Frame,
    FrameReader, FrameWriter, HelloRequest, HelloResponse, LogBatch, Method, ProtocolError,
    RuntimeMode, SubscribeResult, Success, WorkspaceSnapshot, split_snapshot,
};

fn expected_identity() -> ExpectedIdentity {
    ExpectedIdentity {
        runtime_mode: RuntimeMode::User,
        profile: "default".into(),
        directories: Some(DirectoryIdentity {
            config_dir: PathBuf::from("/tmp/v2ray-rs-test/config"),
            data_dir: PathBuf::from("/tmp/v2ray-rs-test/data"),
            cache_dir: PathBuf::from("/tmp/v2ray-rs-test/cache"),
            runtime_dir: PathBuf::from("/tmp/v2ray-rs-test/run"),
            state_dir: PathBuf::from("/tmp/v2ray-rs-test/state"),
        }),
    }
}

fn hello_for(expected: &ExpectedIdentity) -> HelloResponse {
    HelloResponse {
        server_version: "0.23.1".into(),
        protocol_version: 2,
        capabilities: vec!["events".into(), "logs".into()],
        runtime_mode: expected.runtime_mode,
        profile: expected.profile.clone(),
        directories: expected.directories.clone(),
        daemon_uid: unsafe { libc::geteuid() },
    }
}

fn bind_socket(dir: &TempDir) -> (UnixListener, PathBuf) {
    let path = dir.path().join("daemon.sock");
    let listener = UnixListener::bind(&path).expect("bind daemon socket");
    (listener, path)
}

async fn read_request<R: AsyncRead + Unpin>(
    reader: &mut FrameReader<R>,
) -> v2ray_rs_protocol::Request {
    match reader.read_frame().await.expect("read request frame") {
        Some(Frame::Request(request)) => request,
        Some(other) => panic!("expected request frame, got {other:?}"),
        None => panic!("connection closed before request"),
    }
}

async fn write_response<W: AsyncWrite + Unpin>(
    writer: &mut FrameWriter<W>,
    response: v2ray_rs_protocol::Response,
) {
    writer
        .write_frame(&Frame::Response(response))
        .await
        .expect("write response frame");
}

fn split_stream(
    stream: UnixStream,
) -> (
    FrameReader<tokio::net::unix::OwnedReadHalf>,
    FrameWriter<tokio::net::unix::OwnedWriteHalf>,
) {
    let (read_half, write_half) = stream.into_split();
    (FrameReader::new(read_half), FrameWriter::new(write_half))
}

#[tokio::test]
async fn connect_verifies_identity_and_reports_socket() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let request = read_request(&mut reader).await;
        assert_eq!(request.method_name(), "hello");
        let response =
            v2ray_rs_protocol::Response::success(request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;
    });

    let client = DaemonClient::connect(&socket, &expected)
        .await
        .expect("connect and verify identity");
    assert_eq!(client.socket(), socket.as_path());
    server.await.unwrap();
}

#[tokio::test]
async fn connect_unreachable_socket_is_unreachable() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("missing.sock");
    let expected = expected_identity();
    let error = DaemonClient::connect(&socket, &expected)
        .await
        .err()
        .expect("missing socket must fail");
    match error {
        ClientError::Unreachable { path, source } => {
            assert_eq!(path, socket);
            assert_eq!(source.kind(), ErrorKind::NotFound);
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[tokio::test]
async fn connect_unauthorized_errors_map_to_unauthorized() {
    let dir = tempfile::tempdir().unwrap();
    let expected = expected_identity();
    for body in [
        ErrorBody::version_mismatch(),
        ErrorBody::unauthorized("peer rejected"),
    ] {
        let socket = dir.path().join(format!("denied-{:?}.sock", body.code));
        let listener = UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut reader, mut writer) = split_stream(stream);
            let request = read_request(&mut reader).await;
            let response =
                v2ray_rs_protocol::Response::error(request.id, Some("hello".into()), body);
            write_response(&mut writer, response).await;
        });
        let error = DaemonClient::connect(&socket, &expected)
            .await
            .err()
            .expect("rejected hello must fail");
        match error {
            ClientError::Unauthorized { path, reason } => {
                assert_eq!(path, socket);
                assert!(!reason.is_empty());
            }
            other => panic!("unexpected error: {other}"),
        }
        server.await.unwrap();
    }
}

#[tokio::test]
async fn connect_peer_closing_before_hello_is_unauthorized() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, _writer) = split_stream(stream);
        let _request = read_request(&mut reader).await;
    });
    let error = DaemonClient::connect(&socket, &expected)
        .await
        .err()
        .expect("closed peer must fail");
    match error {
        ClientError::Unauthorized { path, reason } => {
            assert_eq!(path, socket);
            assert!(reason.contains("hello"));
        }
        other => panic!("unexpected error: {other}"),
    }
    server.await.unwrap();
}

#[tokio::test]
async fn connect_identity_mismatch_is_protocol_error() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let mut hello = hello_for(&expected);
    hello.profile = "other-profile".into();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;
    });
    let error = DaemonClient::connect(&socket, &expected)
        .await
        .err()
        .expect("identity mismatch must fail");
    assert!(matches!(
        error,
        ClientError::Protocol(ProtocolError::IdentityMismatch(_))
    ));
    server.await.unwrap();
}

#[tokio::test]
async fn connect_rejects_declared_uid_that_differs_from_peer_uid() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let mut hello = hello_for(&expected);
    hello.daemon_uid = hello.daemon_uid.wrapping_add(1);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;
    });
    let error = DaemonClient::connect(&socket, &expected)
        .await
        .err()
        .expect("mismatched declared uid must fail");
    match error {
        ClientError::Unauthorized { path, reason } => {
            assert_eq!(path, socket);
            assert!(reason.contains("uid"), "unexpected reason: {reason}");
        }
        other => panic!("unexpected error: {other}"),
    }
    server.await.unwrap();
}

#[tokio::test]
async fn connect_rejects_mismatched_uid_and_profile_as_unauthorized() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let mut hello = hello_for(&expected);
    hello.profile = "other-profile".into();
    hello.daemon_uid = hello.daemon_uid.wrapping_add(1);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;
    });
    let error = DaemonClient::connect(&socket, &expected)
        .await
        .err()
        .expect("mismatched uid must fail before identity check");
    match error {
        ClientError::Unauthorized { path, reason } => {
            assert_eq!(path, socket);
            assert!(reason.contains("uid"), "unexpected reason: {reason}");
        }
        other => panic!("unexpected error: {other}"),
    }
    server.await.unwrap();
}

#[tokio::test]
async fn call_decodes_response_and_reports_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let (check_tx, check_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        assert_eq!(hello_request.method_name(), "hello");
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;

        let subscribe_request = read_request(&mut reader).await;
        assert_eq!(subscribe_request.method_name(), "subscribe");
        let response = v2ray_rs_protocol::Response::success(
            subscribe_request.id,
            Success::Subscribe(SubscribeResult {
                events: true,
                logs: false,
            }),
        )
        .unwrap();
        write_response(&mut writer, response).await;

        let stalled = read_request(&mut reader).await;
        assert_eq!(stalled.method_name(), "subscribe");
        check_rx.await.unwrap();
        let next = tokio::time::timeout(Duration::from_millis(100), reader.read_frame()).await;
        assert!(
            next.is_err(),
            "timed out client must not write another request"
        );
    });
    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    let result: SubscribeResult = client
        .call(Method::Subscribe {
            events: true,
            logs: false,
        })
        .await
        .expect("subscribe result");
    assert!(result.events);
    assert!(!result.logs);

    let error = client
        .call_with_timeout::<SubscribeResult>(
            Method::Subscribe {
                events: true,
                logs: false,
            },
            Duration::from_secs(1),
        )
        .await
        .expect_err("stalled call must time out");
    match error {
        ClientError::Timeout { method, secs } => {
            assert_eq!(method, "subscribe");
            assert_eq!(secs, 1);
        }
        other => panic!("unexpected error: {other}"),
    }
    let reused = client
        .call_with_timeout::<SubscribeResult>(
            Method::Subscribe {
                events: true,
                logs: false,
            },
            Duration::from_secs(1),
        )
        .await
        .expect_err("reused timed out client must fail");
    match reused {
        ClientError::Protocol(ProtocolError::MalformedFrame(reason)) => {
            assert!(reason.contains("unusable"), "unexpected reason: {reason}");
        }
        other => panic!("unexpected error: {other}"),
    }
    check_tx.send(()).unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn mismatched_response_id_preserves_first_error_and_blocks_next_write() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let (checked_tx, checked_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        assert_eq!(hello_request.method_name(), "hello");
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;

        let request = read_request(&mut reader).await;
        assert_eq!(request.method_name(), "subscribe");
        let response = v2ray_rs_protocol::Response::success(
            request.id + 1,
            Success::Subscribe(SubscribeResult {
                events: true,
                logs: false,
            }),
        )
        .unwrap();
        write_response(&mut writer, response).await;

        checked_rx.await.unwrap();
        let next = tokio::time::timeout(Duration::from_millis(200), reader.read_frame()).await;
        assert!(
            next.is_err(),
            "client must not write another request after a mismatched reply id"
        );
    });
    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    let subscribe = || Method::Subscribe {
        events: true,
        logs: false,
    };
    let first = client
        .call::<SubscribeResult>(subscribe())
        .await
        .expect_err("mismatched reply id must fail");
    match &first {
        ClientError::Protocol(ProtocolError::MalformedResponse(reason)) => {
            assert!(
                reason.contains("does not match"),
                "unexpected reason: {reason}"
            );
        }
        other => panic!("unexpected error: {other}"),
    }
    let second = client
        .call::<SubscribeResult>(subscribe())
        .await
        .expect_err("unusable connection must fail");
    match second {
        ClientError::Protocol(ProtocolError::MalformedFrame(reason)) => {
            assert!(
                reason.contains("unusable") && reason.contains("does not match"),
                "first error must be preserved: {reason}"
            );
        }
        other => panic!("unexpected error: {other}"),
    }
    checked_tx.send(()).unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn subscribe_events_logs_and_dropped_counter() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;

        let subscribe_request = read_request(&mut reader).await;
        assert_eq!(subscribe_request.method_name(), "subscribe");
        let response = v2ray_rs_protocol::Response::success(
            subscribe_request.id,
            Success::Subscribe(SubscribeResult {
                events: true,
                logs: true,
            }),
        )
        .unwrap();
        write_response(&mut writer, response).await;

        for index in 0u64..66 {
            let batch = LogBatch::new(5, vec![format!("line-{index}")], 0);
            writer.write_frame(&Frame::Log(batch)).await.unwrap();
        }
        writer
            .write_frame(&Frame::Event(Event::Advisory {
                message: "notice".into(),
                subscription_id: None,
            }))
            .await
            .unwrap();
        writer
            .write_frame(&Frame::Log(LogBatch::new(5, vec!["tail".into()], 0)))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    let subscription = client.subscribe(true, true).await.unwrap();
    assert!(subscription.events);
    assert!(subscription.logs);
    let event = client.next_event().await.unwrap();
    match event {
        Event::Advisory { message, .. } => assert_eq!(message, "notice"),
        other => panic!("unexpected event: {other:?}"),
    }
    assert_eq!(client.take_dropped_logs(), 2);
    assert_eq!(client.take_dropped_logs(), 0);

    let first = client.next_log().await.unwrap();
    assert_eq!(first.lines, vec!["line-2".to_string()]);
    assert_eq!(first.dropped, 0);
    let mut seen = first;
    while seen.lines != vec!["tail".to_string()] {
        seen = client.next_log().await.unwrap();
        assert_eq!(seen.dropped, 0);
    }
    server.abort();
}

#[tokio::test]
async fn read_log_folds_dropped_counts_when_not_taken() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;

        let subscribe_request = read_request(&mut reader).await;
        let response = v2ray_rs_protocol::Response::success(
            subscribe_request.id,
            Success::Subscribe(SubscribeResult {
                events: true,
                logs: true,
            }),
        )
        .unwrap();
        write_response(&mut writer, response).await;

        for index in 0u64..66 {
            let batch = LogBatch::new(5, vec![format!("line-{index}")], 0);
            writer.write_frame(&Frame::Log(batch)).await.unwrap();
        }
        writer
            .write_frame(&Frame::Event(Event::Advisory {
                message: "notice".into(),
                subscription_id: None,
            }))
            .await
            .unwrap();
        writer
            .write_frame(&Frame::Log(LogBatch::new(5, vec!["tail".into()], 0)))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    client.subscribe(true, true).await.unwrap();
    let event = client.next_event().await.unwrap();
    match event {
        Event::Advisory { message, .. } => assert_eq!(message, "notice"),
        other => panic!("unexpected event: {other:?}"),
    }
    let first = client.next_log().await.unwrap();
    assert_eq!(first.lines, vec!["line-2".to_string()]);
    assert_eq!(first.dropped, 2);
    assert_eq!(client.take_dropped_logs(), 0);
    server.abort();
}

fn snapshot_with_empty_subscriptions(count: usize, revision: u64) -> WorkspaceSnapshot {
    use v2ray_rs_core::models::{AppSettings, RoutingRuleSet, Subscription};
    let subscriptions = (0..count)
        .map(|index| {
            Subscription::new_from_url(
                format!("sub-{index}"),
                format!("https://example.com/{index}"),
            )
        })
        .collect();
    WorkspaceSnapshot {
        revision,
        settings: AppSettings::default(),
        routing_rules: RoutingRuleSet::default(),
        presets: Vec::new(),
        subscriptions,
        manual_nodes: Vec::new(),
        latency: Default::default(),
        load_errors: Vec::new(),
    }
}

async fn write_snapshot_events<W: AsyncWrite + Unpin>(
    writer: &mut FrameWriter<W>,
    snapshot: &WorkspaceSnapshot,
) {
    for part in split_snapshot(snapshot).expect("split snapshot") {
        writer
            .write_frame(&Frame::Event(Event::SnapshotPart {
                revision: part.revision,
                part_index: part.part_index,
                part_count: part.part_count,
                body: part.body,
            }))
            .await
            .expect("write snapshot part");
    }
    writer
        .write_frame(&Frame::Event(Event::SnapshotCommit {
            revision: snapshot.revision,
        }))
        .await
        .expect("write snapshot commit");
}

async fn write_subscribe_response<W: AsyncWrite + Unpin>(writer: &mut FrameWriter<W>, id: u64) {
    let response = v2ray_rs_protocol::Response::success(
        id,
        Success::Subscribe(SubscribeResult {
            events: true,
            logs: false,
        }),
    )
    .expect("subscribe response");
    write_response(writer, response).await;
}

#[tokio::test]
async fn subscribe_snapshot_assembles_initial_snapshot_over_event_cap() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let snapshot = snapshot_with_empty_subscriptions(260, 91);
    let part_count = split_snapshot(&snapshot).unwrap().len();
    assert!(
        part_count > 256,
        "fixture must exceed the 256-event buffer cap"
    );
    let server_snapshot = snapshot.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;

        let subscribe_request = read_request(&mut reader).await;
        assert_eq!(subscribe_request.method_name(), "subscribe");
        write_snapshot_events(&mut writer, &server_snapshot).await;
        write_subscribe_response(&mut writer, subscribe_request.id).await;

        let unsubscribe_request = read_request(&mut reader).await;
        assert_eq!(unsubscribe_request.method_name(), "unsubscribe");
        let response =
            v2ray_rs_protocol::Response::success(unsubscribe_request.id, Success::Unsubscribe(()))
                .unwrap();
        write_response(&mut writer, response).await;
    });

    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    let assembled = client
        .subscribe_snapshot(Duration::from_secs(5))
        .await
        .expect("assembled snapshot");
    assert_eq!(assembled.revision, snapshot.revision);
    assert_eq!(assembled.subscriptions.len(), snapshot.subscriptions.len());
    assert_eq!(
        assembled.subscriptions[0].name,
        snapshot.subscriptions[0].name
    );
    client.call::<()>(Method::Unsubscribe).await.unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn subscribe_snapshot_reuse_discards_stale_queued_snapshot_events() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let first = snapshot_with_empty_subscriptions(1, 1);
    let second = snapshot_with_empty_subscriptions(1, 2);
    let stale = snapshot_with_empty_subscriptions(1, 99);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;

        let subscribe_request = read_request(&mut reader).await;
        assert_eq!(subscribe_request.method_name(), "subscribe");
        write_snapshot_events(&mut writer, &first).await;
        write_subscribe_response(&mut writer, subscribe_request.id).await;

        let unsubscribe_request = read_request(&mut reader).await;
        assert_eq!(unsubscribe_request.method_name(), "unsubscribe");
        write_snapshot_events(&mut writer, &stale).await;
        let response =
            v2ray_rs_protocol::Response::success(unsubscribe_request.id, Success::Unsubscribe(()))
                .unwrap();
        write_response(&mut writer, response).await;

        let subscribe_request = read_request(&mut reader).await;
        assert_eq!(subscribe_request.method_name(), "subscribe");
        write_snapshot_events(&mut writer, &second).await;
        write_subscribe_response(&mut writer, subscribe_request.id).await;
        writer
            .write_frame(&Frame::Event(Event::Advisory {
                message: "after".into(),
                subscription_id: None,
            }))
            .await
            .unwrap();

        let unsubscribe_request = read_request(&mut reader).await;
        assert_eq!(unsubscribe_request.method_name(), "unsubscribe");
        let response =
            v2ray_rs_protocol::Response::success(unsubscribe_request.id, Success::Unsubscribe(()))
                .unwrap();
        write_response(&mut writer, response).await;
    });

    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    let assembled = client
        .subscribe_snapshot(Duration::from_secs(5))
        .await
        .expect("first snapshot");
    assert_eq!(assembled.revision, 1);
    client.call::<()>(Method::Unsubscribe).await.unwrap();

    let assembled = client
        .subscribe_snapshot(Duration::from_secs(5))
        .await
        .expect("second snapshot");
    assert_eq!(assembled.revision, 2);
    match client.next_event().await.unwrap() {
        Event::Advisory { message, .. } => assert_eq!(message, "after"),
        other => panic!("unexpected event: {other:?}"),
    }
    client.call::<()>(Method::Unsubscribe).await.unwrap();
    server.await.unwrap();
}

fn raw_frame_label(raw: v2ray_rs_protocol::RawFrame) -> String {
    match raw {
        v2ray_rs_protocol::RawFrame::Event(Event::Advisory { message, .. }) => {
            format!("event:{message}")
        }
        v2ray_rs_protocol::RawFrame::Log(batch) => format!("log:{}", batch.lines.join(",")),
        other => panic!("unexpected raw frame: {other:?}"),
    }
}

#[tokio::test]
async fn mixed_event_and_log_queue_preserves_order_across_lanes() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;

        let subscribe_request = read_request(&mut reader).await;
        assert_eq!(subscribe_request.method_name(), "subscribe");
        writer
            .write_frame(&Frame::Log(LogBatch::new(5, vec!["log-1".into()], 0)))
            .await
            .unwrap();
        writer
            .write_frame(&Frame::Event(Event::Advisory {
                message: "event-1".into(),
                subscription_id: None,
            }))
            .await
            .unwrap();
        writer
            .write_frame(&Frame::Log(LogBatch::new(5, vec!["log-2".into()], 0)))
            .await
            .unwrap();
        let response = v2ray_rs_protocol::Response::success(
            subscribe_request.id,
            Success::Subscribe(SubscribeResult {
                events: true,
                logs: true,
            }),
        )
        .unwrap();
        write_response(&mut writer, response).await;
        writer
            .write_frame(&Frame::Log(LogBatch::new(5, vec!["log-3".into()], 0)))
            .await
            .unwrap();
        writer
            .write_frame(&Frame::Event(Event::Advisory {
                message: "event-2".into(),
                subscription_id: None,
            }))
            .await
            .unwrap();
        writer
            .write_frame(&Frame::Log(LogBatch::new(5, vec!["log-4".into()], 0)))
            .await
            .unwrap();

        let unsubscribe_request = read_request(&mut reader).await;
        assert_eq!(unsubscribe_request.method_name(), "unsubscribe");
        let response =
            v2ray_rs_protocol::Response::success(unsubscribe_request.id, Success::Unsubscribe(()))
                .unwrap();
        write_response(&mut writer, response).await;
    });

    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    client.subscribe(true, true).await.unwrap();

    let mut order = Vec::new();
    for _ in 0..6 {
        let raw = client
            .read_raw()
            .await
            .unwrap()
            .expect("frame before unsubscribe");
        order.push(raw_frame_label(raw));
    }
    assert_eq!(
        order,
        vec![
            "log:log-1",
            "event:event-1",
            "log:log-2",
            "log:log-3",
            "event:event-2",
            "log:log-4",
        ]
    );

    client.call::<()>(Method::Unsubscribe).await.unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn read_raw_folds_dropped_log_counts_from_queue_overflow() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;

        let subscribe_request = read_request(&mut reader).await;
        assert_eq!(subscribe_request.method_name(), "subscribe");
        for index in 0u64..66 {
            let batch = LogBatch::new(5, vec![format!("line-{index}")], 0);
            writer.write_frame(&Frame::Log(batch)).await.unwrap();
        }
        let response = v2ray_rs_protocol::Response::success(
            subscribe_request.id,
            Success::Subscribe(SubscribeResult {
                events: true,
                logs: true,
            }),
        )
        .unwrap();
        write_response(&mut writer, response).await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    });

    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    client.subscribe(true, true).await.unwrap();
    let Some(v2ray_rs_protocol::RawFrame::Log(batch)) = client.read_raw().await.unwrap() else {
        panic!("expected queued log batch");
    };
    assert_eq!(batch.lines, vec!["line-2".to_string()]);
    assert_eq!(batch.dropped, 2);
    assert_eq!(client.take_dropped_logs(), 0);
    server.abort();
}

#[tokio::test]
async fn event_overflow_while_draining_logs_reports_and_sticks() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;

        let subscribe_request = read_request(&mut reader).await;
        let response = v2ray_rs_protocol::Response::success(
            subscribe_request.id,
            Success::Subscribe(SubscribeResult {
                events: true,
                logs: true,
            }),
        )
        .unwrap();
        write_response(&mut writer, response).await;

        for index in 0..257 {
            writer
                .write_frame(&Frame::Event(Event::Advisory {
                    message: format!("event-{index}"),
                    subscription_id: None,
                }))
                .await
                .unwrap();
        }
        writer
            .write_frame(&Frame::Log(LogBatch::new(5, vec!["tail".into()], 0)))
            .await
            .unwrap();
    });

    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    client.subscribe(true, true).await.unwrap();
    let error = client
        .next_log()
        .await
        .expect_err("257 queued events must overflow the event cap");
    match error {
        ClientError::Protocol(ProtocolError::MalformedFrame(reason)) => {
            assert!(reason.contains("overflowed"), "unexpected reason: {reason}");
        }
        other => panic!("unexpected error: {other}"),
    }
    let reused = client
        .next_event()
        .await
        .expect_err("overflowed connection must stay unusable");
    match reused {
        ClientError::Protocol(ProtocolError::MalformedFrame(reason)) => {
            assert!(reason.contains("overflowed"), "unexpected reason: {reason}");
        }
        other => panic!("unexpected error: {other}"),
    }
    server.abort();
}

#[tokio::test]
async fn subscribe_workspace_assembles_large_snapshot_and_queues_logs() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let snapshot = snapshot_with_empty_subscriptions(260, 77);
    let part_count = split_snapshot(&snapshot).unwrap().len();
    assert!(
        part_count > 256,
        "fixture must exceed the 256-event buffer cap"
    );
    let server_snapshot = snapshot.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;

        let subscribe_request = read_request(&mut reader).await;
        match subscribe_request.method {
            Method::Subscribe { events, logs } => {
                assert!(events, "snapshot subscription must request events");
                assert!(logs, "snapshot subscription must request logs");
            }
            other => panic!("unexpected method: {other:?}"),
        }
        writer
            .write_frame(&Frame::Log(LogBatch::new(5, vec!["during".into()], 0)))
            .await
            .unwrap();
        let response = v2ray_rs_protocol::Response::success(
            subscribe_request.id,
            Success::Subscribe(SubscribeResult {
                events: true,
                logs: true,
            }),
        )
        .unwrap();
        write_snapshot_events(&mut writer, &server_snapshot).await;
        write_response(&mut writer, response).await;
        writer
            .write_frame(&Frame::Log(LogBatch::new(5, vec!["tail".into()], 0)))
            .await
            .unwrap();
        writer
            .write_frame(&Frame::Event(Event::Advisory {
                message: "after".into(),
                subscription_id: None,
            }))
            .await
            .unwrap();

        let plain_request = read_request(&mut reader).await;
        match plain_request.method {
            Method::Subscribe { events, logs } => {
                assert!(!events);
                assert!(logs);
            }
            other => panic!("unexpected method: {other:?}"),
        }
        let response = v2ray_rs_protocol::Response::success(
            plain_request.id,
            Success::Subscribe(SubscribeResult {
                events: false,
                logs: true,
            }),
        )
        .unwrap();
        write_response(&mut writer, response).await;
        writer
            .write_frame(&Frame::Log(LogBatch::new(6, vec!["direct".into()], 0)))
            .await
            .unwrap();
    });

    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    let assembled = client
        .subscribe_workspace(true, true, Duration::from_secs(5))
        .await
        .expect("assembled snapshot")
        .expect("events subscription returns a snapshot");
    assert_eq!(assembled.revision, snapshot.revision);
    assert_eq!(assembled.subscriptions.len(), snapshot.subscriptions.len());
    assert_eq!(
        assembled.subscriptions[0].name,
        snapshot.subscriptions[0].name
    );
    assert_eq!(client.next_log().await.unwrap().lines, vec!["during"]);
    assert_eq!(client.next_log().await.unwrap().lines, vec!["tail"]);
    let Event::Advisory { message, .. } = client.next_event().await.unwrap() else {
        panic!("expected advisory");
    };
    assert_eq!(message, "after");

    let snapshot = client
        .subscribe_workspace(false, true, Duration::from_secs(5))
        .await
        .expect("plain subscription");
    assert!(snapshot.is_none());
    assert_eq!(client.next_log().await.unwrap().lines, vec!["direct"]);
    server.await.unwrap();
}

#[tokio::test]
async fn stream_eof_is_reported_and_marks_connection_unusable() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;
    });

    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    server.await.unwrap();
    assert!(
        client.read_raw().await.unwrap().is_none(),
        "clean stream end is reported as None"
    );
    let error = client
        .next_event()
        .await
        .expect_err("EOF while waiting for an event must fail");
    assert!(matches!(
        error,
        ClientError::Protocol(ProtocolError::UnexpectedEof)
    ));
    let reused = client
        .next_event()
        .await
        .expect_err("closed connection must stay unusable");
    match reused {
        ClientError::Protocol(ProtocolError::MalformedFrame(reason)) => {
            assert!(reason.contains("unusable"), "unexpected reason: {reason}");
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[tokio::test]
async fn stream_request_frame_is_reported_and_marks_connection_unusable() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;
        writer
            .write_frame(&Frame::Request(v2ray_rs_protocol::Request::new(
                1,
                Method::Unsubscribe,
            )))
            .await
            .unwrap();
    });

    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    let error = client
        .next_event()
        .await
        .expect_err("server request frame must fail the event lane");
    match error {
        ClientError::Protocol(ProtocolError::MalformedFrame(reason)) => {
            assert!(
                reason.contains("server sent a request frame"),
                "unexpected reason: {reason}"
            );
        }
        other => panic!("unexpected error: {other}"),
    }
    let reused = client
        .next_log()
        .await
        .expect_err("desynchronized connection must stay unusable");
    match reused {
        ClientError::Protocol(ProtocolError::MalformedFrame(reason)) => {
            assert!(
                reason.contains("unusable") && reason.contains("server sent a request frame"),
                "first error must be preserved: {reason}"
            );
        }
        other => panic!("unexpected error: {other}"),
    }
    server.await.unwrap();
}

#[tokio::test]
async fn subscribe_workspace_eof_reports_stream_error() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let hello_request = read_request(&mut reader).await;
        let response =
            v2ray_rs_protocol::Response::success(hello_request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;
        let request = read_request(&mut reader).await;
        assert_eq!(request.method_name(), "subscribe");
    });

    let mut client = DaemonClient::connect(&socket, &expected).await.unwrap();
    let error = client
        .subscribe_workspace(true, false, Duration::from_secs(5))
        .await
        .expect_err("EOF before snapshot must fail");
    assert!(matches!(
        error,
        ClientError::Protocol(ProtocolError::UnexpectedEof)
    ));
    let reused = client
        .call::<()>(Method::Unsubscribe)
        .await
        .expect_err("connection closed during snapshot must stay unusable");
    match reused {
        ClientError::Protocol(ProtocolError::MalformedFrame(reason)) => {
            assert!(reason.contains("unusable"), "unexpected reason: {reason}");
        }
        other => panic!("unexpected error: {other}"),
    }
    server.await.unwrap();
}

#[tokio::test]
async fn hello_request_advertises_client_capabilities() {
    let dir = tempfile::tempdir().unwrap();
    let (listener, socket) = bind_socket(&dir);
    let expected = expected_identity();
    let hello = hello_for(&expected);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = split_stream(stream);
        let request = read_request(&mut reader).await;
        let Method::Hello(HelloRequest { client, .. }) = request.method else {
            panic!("expected hello method");
        };
        assert!(!client.is_empty());
        let response =
            v2ray_rs_protocol::Response::success(request.id, Success::Hello(hello)).unwrap();
        write_response(&mut writer, response).await;
    });
    DaemonClient::connect(&socket, &expected).await.unwrap();
    server.await.unwrap();
}
