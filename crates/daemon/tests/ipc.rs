use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixDatagram, UnixStream};
use tokio::process::{Child, Command};
use tokio::sync::{Barrier, Notify};
use tokio::time::timeout;
use v2ray_rs_core::models::{
    AppSettings, Language, Preset, RoutingRuleSet, Subscription, SubscriptionNode,
    SubscriptionSource,
};
use v2ray_rs_core::persistence::{
    AppPaths, load_routing_rules, load_settings, load_subscriptions, save_settings,
    save_subscriptions,
};
use v2ray_rs_core::profile::AppProfile;
use v2ray_rs_protocol::{
    ClientConnection, Collection, DaemonStatus, DirectoryIdentity, ErrorCode, Event,
    ExpectedIdentity, Frame, HelloRequest, MAX_FRAME_BYTES, Method, MutationResult,
    PROTOCOL_VERSION, PrivilegesReport, ProtocolError, RawFrame, Request, RuntimeMode,
    SettingsUpdateResult, SnapshotAssembler, SubscribeResult, WorkspaceSnapshot,
    WorkspaceSnapshotResult, connect, encode_frame, hello, verify_identity,
};

const TIMEOUT: Duration = Duration::from_secs(10);
const NODE_COUNT: usize = 700;
const NODE_PADDING_BYTES: usize = 6144;
const STALL_MUTATIONS: u64 = 500;

fn make_node(index: usize, remark: String) -> SubscriptionNode {
    serde_json::from_value(json!({
        "node": {
            "protocol": "vless",
            "address": "127.0.0.1",
            "port": 443,
            "uuid": "550e8400-e29b-41d4-a716-446655440000",
            "remark": remark
        },
        "enabled": true
    }))
    .unwrap_or_else(|err| panic!("valid local node fixture {index}: {err}"))
}

fn preload_large_subscription(paths: &AppPaths) {
    let mut blob = String::new();
    for index in 0..NODE_COUNT {
        blob.push_str(&format!(
            "vless://550e8400-e29b-41d4-a716-44665544{:04}@127.0.0.1:{}#node-{index}\n",
            index % 10_000,
            10_000 + index
        ));
    }
    let blob_path = paths.subscription_blobs_dir().join("large-local.txt");
    std::fs::write(&blob_path, blob).expect("write local subscription fixture");

    let mut subscription =
        Subscription::new_from_file("large-local", blob_path.to_string_lossy().into_owned());
    subscription.nodes = (0..NODE_COUNT)
        .map(|index| {
            make_node(
                index,
                format!("node-{index}-{}", "x".repeat(NODE_PADDING_BYTES)),
            )
        })
        .collect();
    save_subscriptions(paths, &[subscription]).expect("save large local subscription");
}

fn assert_large_subscription_nodes(subscription: &Subscription) {
    assert_eq!(subscription.name, "large-local");
    assert_eq!(subscription.nodes.len(), NODE_COUNT);
    let padding = "x".repeat(NODE_PADDING_BYTES);
    for (index, entry) in subscription.nodes.iter().enumerate() {
        let expected_remark = format!("node-{index}-{padding}");
        assert_eq!(
            entry.node.remark(),
            Some(expected_remark.as_str()),
            "node {index} identity mismatch"
        );
        assert_eq!(entry.node.address(), "127.0.0.1", "node {index} address");
        assert_eq!(entry.node.port(), 443, "node {index} port");
        assert_eq!(entry.node.protocol_name(), "vless", "node {index} protocol");
        assert!(entry.enabled, "node {index} enabled");
    }
}

struct Harness {
    _tmp: TempDir,
    root: PathBuf,
    paths: AppPaths,
    settings: AppSettings,
    socket: PathBuf,
    pid_file: PathBuf,
    notify: UnixDatagram,
    child: Child,
    reaped: bool,
}

impl Harness {
    async fn start(preload: impl FnOnce(&AppPaths)) -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().to_path_buf();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
            .expect("private temp root");
        let paths = AppPaths::for_profile_in(AppProfile::Test, &root);
        paths.ensure_dirs().expect("workspace dirs");

        let settings = AppSettings {
            auto_update_subscriptions: false,
            auto_update_geodata: false,
            ..AppSettings::default()
        };
        save_settings(&paths, &settings).expect("save settings");
        preload(&paths);

        let socket = root.join("v2ray-rsd.sock");
        let pid_file = root.join("v2ray-rsd.pid");
        let notify_path = root.join("notify.sock");
        let notify = UnixDatagram::bind(&notify_path).expect("bind notify socket");
        let stderr_log = std::fs::File::create(root.join("daemon.stderr")).expect("stderr log");

        let mut command = Command::new(env!("CARGO_BIN_EXE_v2ray-rsd"));
        command
            .arg("--profile")
            .arg("test")
            .arg("--config-dir")
            .arg(paths.config_dir())
            .arg("--data-dir")
            .arg(paths.data_dir())
            .arg("--cache-dir")
            .arg(paths.cache_dir())
            .arg("--runtime-dir")
            .arg(paths.runtime_dir())
            .arg("--state-dir")
            .arg(paths.state_dir())
            .arg("--socket")
            .arg(&socket)
            .arg("--pid-file")
            .arg(&pid_file)
            .arg("--log-level")
            .arg("info")
            .env("NOTIFY_SOCKET", &notify_path)
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("xdg-config"))
            .env("XDG_DATA_HOME", root.join("xdg-data"))
            .env("XDG_CACHE_HOME", root.join("xdg-cache"))
            .env("XDG_STATE_HOME", root.join("xdg-state"))
            .env("XDG_RUNTIME_DIR", root.join("xdg-runtime"))
            .env_remove("V2RAY_RS_CONFIG_DIR")
            .env_remove("V2RAY_RS_DATA_DIR")
            .env_remove("V2RAY_RS_CACHE_DIR")
            .env_remove("V2RAY_RS_RUNTIME_DIR")
            .env_remove("V2RAY_RS_STATE_DIR")
            .env_remove("V2RAY_RS_SOCKET")
            .env_remove("V2RAY_RS_PROFILE")
            .env_remove("V2RAY_RS_PEER_GROUP")
            .env_remove("V2RAYRS_ANTIDPI_STATE")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr_log))
            .kill_on_drop(true);
        let child = command.spawn().expect("spawn v2ray-rsd");

        let mut harness = Self {
            _tmp: tmp,
            root,
            paths,
            settings,
            socket,
            pid_file,
            notify,
            child,
            reaped: false,
        };
        harness.wait_ready().await;
        harness
    }

    fn pid(&self) -> u32 {
        self.child.id().expect("daemon pid")
    }

    fn diagnostics(&self) -> String {
        let stderr = std::fs::read_to_string(self.root.join("daemon.stderr")).unwrap_or_default();
        let log = std::fs::read_to_string(self.paths.logs_dir().join("v2ray-rsd.log"))
            .unwrap_or_default();
        format!("stderr={stderr:?} log={log:?}")
    }

    async fn wait_ready(&mut self) {
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        let mut buf = [0u8; 64];
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "v2ray-rsd did not report READY=1: {}",
            self.diagnostics()
        );
        let result = timeout(remaining, self.notify.recv(&mut buf)).await;
        let n = match result {
            Ok(Ok(n)) => n,
            Ok(Err(err)) => panic!("read readiness datagram: {err}"),
            Err(_) => panic!("timed out waiting for READY=1: {}", self.diagnostics()),
        };
        if &buf[..n] == b"READY=1" {
            return;
        }
        panic!(
            "unexpected readiness datagram {:?}: {}",
            String::from_utf8_lossy(&buf[..n]),
            self.diagnostics()
        );
    }

    fn signal(&self, signal: libc::c_int) {
        let rc = unsafe { libc::kill(self.pid() as libc::pid_t, signal) };
        assert_eq!(
            rc,
            0,
            "kill({}, {signal}): {}",
            self.pid(),
            std::io::Error::last_os_error()
        );
    }

    async fn await_stopping(&mut self) {
        let mut buf = [0u8; 64];
        let n = timeout(TIMEOUT, self.notify.recv(&mut buf))
            .await
            .expect("STOPPING datagram timed out")
            .expect("read STOPPING datagram");
        assert_eq!(&buf[..n], b"STOPPING=1");
    }

    async fn shutdown(mut self) {
        self.signal(libc::SIGTERM);
        let _status = timeout(Duration::from_secs(15), self.child.wait())
            .await
            .expect("daemon shutdown timed out")
            .expect("wait daemon");
        self.reaped = true;
        assert!(!self.socket.exists(), "socket must be removed on exit");
        assert!(!self.pid_file.exists(), "pid file must be removed on exit");
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        if let Ok(Some(_)) = self.child.try_wait() {
            return;
        }
        let _ = self.child.start_kill();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

async fn connect_hello(socket: &Path) -> ClientConnection {
    let mut connection = timeout(TIMEOUT, connect(socket))
        .await
        .expect("connect timed out")
        .expect("connect daemon socket");
    let response = timeout(
        TIMEOUT,
        hello(
            &mut connection,
            HelloRequest::new("ipc-tests", vec!["events".into()]),
        ),
    )
    .await
    .expect("hello timed out")
    .expect("hello succeeded");
    assert_eq!(response.protocol_version, PROTOCOL_VERSION);
    connection
}

async fn subscribe_events(connection: &mut ClientConnection) -> SubscribeResult {
    let response = timeout(
        TIMEOUT,
        connection.call(Method::Subscribe {
            events: true,
            logs: false,
        }),
    )
    .await
    .expect("subscribe timed out")
    .expect("subscribe succeeded");
    response.decode("subscribe").expect("decode subscribe")
}

async fn next_snapshot(
    connection: &mut ClientConnection,
    assembler: &mut SnapshotAssembler,
) -> WorkspaceSnapshot {
    timeout(TIMEOUT, async {
        loop {
            let event = connection.read_event().await.expect("read event");
            let commit = matches!(&event, Event::SnapshotCommit { .. });
            if let Some(snapshot) = assembler.apply_event(&event).expect("valid snapshot event") {
                assert!(commit, "snapshot completed without a commit");
                return snapshot;
            }
            assert!(!commit, "snapshot commit arrived before all parts");
        }
    })
    .await
    .expect("timed out waiting for complete snapshot")
}

#[tokio::test]
async fn hello_rejections_unknown_method_and_reply_only_unsubscribed() {
    let h = Harness::start(|_| {}).await;

    let mut connection = timeout(TIMEOUT, connect(&h.socket))
        .await
        .expect("connect timed out")
        .expect("connect daemon socket");
    let hello_response = timeout(
        TIMEOUT,
        hello(
            &mut connection,
            HelloRequest::new("ipc-tests", vec!["events".into()]),
        ),
    )
    .await
    .expect("hello timed out")
    .expect("hello succeeded");
    assert_eq!(hello_response.protocol_version, PROTOCOL_VERSION);
    assert!(!hello_response.server_version.is_empty());
    assert_eq!(hello_response.runtime_mode, RuntimeMode::User);
    assert_eq!(hello_response.profile, h.paths.profile().qualifier());
    assert_eq!(hello_response.daemon_uid, unsafe { libc::geteuid() });
    assert_eq!(
        hello_response.directories,
        Some(DirectoryIdentity::from_paths(&h.paths))
    );
    for capability in ["workspace", "events", "logs"] {
        assert!(
            hello_response
                .capabilities
                .iter()
                .any(|candidate| candidate == capability),
            "missing capability {capability}"
        );
    }

    let expected = ExpectedIdentity::from_paths(&h.paths);
    verify_identity(&hello_response, &expected).expect("real daemon identity matches workspace");
    let mut wrong_profile = expected.clone();
    wrong_profile.profile = "v2ray-rs-other".into();
    assert!(matches!(
        verify_identity(&hello_response, &wrong_profile),
        Err(ProtocolError::IdentityMismatch(_))
    ));
    let mut wrong_directories = DirectoryIdentity::from_paths(&h.paths);
    wrong_directories.state_dir = h.root.join("other-state");
    let wrong_directories = ExpectedIdentity {
        runtime_mode: RuntimeMode::User,
        profile: expected.profile.clone(),
        directories: Some(wrong_directories),
    };
    assert!(matches!(
        verify_identity(&hello_response, &wrong_directories),
        Err(ProtocolError::IdentityMismatch(_))
    ));
    let wrong_mode = ExpectedIdentity {
        runtime_mode: RuntimeMode::System,
        profile: "v2ray-rs".into(),
        directories: None,
    };
    assert!(matches!(
        verify_identity(&hello_response, &wrong_mode),
        Err(ProtocolError::IdentityMismatch(_))
    ));

    let mut outdated = timeout(TIMEOUT, connect(&h.socket))
        .await
        .expect("connect timed out")
        .expect("connect daemon socket");
    let mut outdated_request = HelloRequest::new("old-client", Vec::new());
    outdated_request.protocol_version = PROTOCOL_VERSION + 1;
    timeout(
        TIMEOUT,
        outdated.send_request(Request::new(7, Method::Hello(outdated_request))),
    )
    .await
    .expect("version mismatch send timed out")
    .expect("send incompatible hello");
    let raw = timeout(TIMEOUT, outdated.read_raw())
        .await
        .expect("version mismatch response timed out")
        .expect("read version mismatch response")
        .expect("version mismatch response frame");
    let response = match raw {
        RawFrame::Response(response) => response,
        other => panic!("expected version mismatch response, got {other:?}"),
    };
    assert_eq!(response.id, 7);
    assert!(
        response.result.is_none(),
        "version mismatch returned a success payload"
    );
    let body = response.error.expect("version mismatch error");
    assert_eq!(body.code, ErrorCode::VersionMismatch);
    assert_eq!(body.details, json!({"supported": [PROTOCOL_VERSION]}));
    assert!(
        timeout(TIMEOUT, outdated.read_raw())
            .await
            .expect("EOF wait timed out")
            .expect("read after version mismatch")
            .is_none(),
        "daemon must close after version_mismatch"
    );

    let mut oversized =
        ClientConnection::new(UnixStream::connect(&h.socket).await.expect("raw connect"));
    let payload = vec![b'x'; MAX_FRAME_BYTES];
    timeout(TIMEOUT, async {
        oversized
            .get_mut()
            .write_all(&payload)
            .await
            .expect("write oversized frame");
        oversized.get_mut().flush().await.expect("flush oversized");
    })
    .await
    .expect("writing oversized frame timed out");
    let raw = timeout(TIMEOUT, oversized.read_raw())
        .await
        .expect("oversized response timed out")
        .expect("read oversized response")
        .expect("oversized error response");
    let response = match raw {
        RawFrame::Response(response) => response,
        other => panic!("expected oversized error response, got {other:?}"),
    };
    assert_eq!(response.id, 0);
    assert_eq!(response.method, None);
    let body = response.error.expect("payload_too_large error");
    assert_eq!(body.code, ErrorCode::PayloadTooLarge);
    assert_eq!(body.details["limit"], json!(MAX_FRAME_BYTES));
    assert!(
        timeout(TIMEOUT, oversized.read_raw())
            .await
            .expect("EOF wait timed out")
            .expect("read after oversized frame")
            .is_none(),
        "daemon must close after payload_too_large"
    );

    let unknown =
        b"{\"type\":\"request\",\"id\":4242,\"method\":\"not_a_method\",\"params\":null}\n";
    timeout(TIMEOUT, async {
        connection
            .get_mut()
            .write_all(unknown)
            .await
            .expect("write unknown request");
        connection.get_mut().flush().await.expect("flush unknown");
    })
    .await
    .expect("writing unknown request timed out");
    let raw = timeout(TIMEOUT, connection.read_raw())
        .await
        .expect("unknown response timed out")
        .expect("read unknown response")
        .expect("unknown method response");
    let response = match raw {
        RawFrame::Response(response) => response,
        other => panic!("expected unknown method error response, got {other:?}"),
    };
    assert_eq!(response.id, 4242);
    assert_eq!(response.method.as_deref(), Some("not_a_method"));
    assert!(response.result.is_none());
    let body = response.error.expect("unknown_method error");
    assert_eq!(body.code, ErrorCode::UnknownMethod);
    assert_eq!(body.details["method"], "not_a_method");

    let status_response = timeout(TIMEOUT, connection.call(Method::DaemonStatus))
        .await
        .expect("status timed out")
        .expect("status after unknown method");
    let status: DaemonStatus = status_response
        .decode("daemon_status")
        .expect("decode daemon status");
    assert_eq!(status.pid, h.pid());
    assert_eq!(status.profile, h.paths.profile().qualifier());
    assert_eq!(status.daemon_uid, unsafe { libc::geteuid() });

    let mut mutator = connect_hello(&h.socket).await;
    let mutation_response = timeout(
        TIMEOUT,
        mutator.call(Method::SubscriptionAdd {
            name: "reply-only-trigger".into(),
            source: SubscriptionSource::Url {
                url: "https://example.invalid/sub".into(),
            },
        }),
    )
    .await
    .expect("mutation timed out")
    .expect("subscription add succeeded");
    let mutation: MutationResult = mutation_response
        .decode("subscription_add")
        .expect("decode subscription add");
    assert!(mutation.revision > 0);

    assert!(
        timeout(Duration::from_millis(200), connection.read_raw())
            .await
            .is_err(),
        "unsubscribed client received unsolicited stream traffic"
    );
    assert!(
        timeout(Duration::from_millis(200), mutator.read_raw())
            .await
            .is_err(),
        "unsubscribed mutator received unsolicited stream traffic"
    );
    let status_response = timeout(TIMEOUT, connection.call(Method::DaemonStatus))
        .await
        .expect("status timeout")
        .expect("status after idle");
    let _status: DaemonStatus = status_response
        .decode("daemon_status")
        .expect("decode daemon status");

    h.shutdown().await;
}

#[tokio::test]
async fn concurrent_writes_conflict_and_snapshots_stay_monotonic_and_complete() {
    let h = Harness::start(|_| {}).await;

    let mut observer = connect_hello(&h.socket).await;
    let subscribed = subscribe_events(&mut observer).await;
    assert!(subscribed.events);
    assert!(!subscribed.logs);
    let mut observer_assembler = SnapshotAssembler::new();
    let initial = next_snapshot(&mut observer, &mut observer_assembler).await;
    assert_eq!(initial.revision, 0);
    assert_eq!(initial.settings, h.settings);
    assert!(initial.presets.is_empty());

    let baseline = initial.settings.clone();
    let mut next_a = baseline.clone();
    next_a.language = Language::Russian;
    let mut next_b = baseline.clone();
    next_b.notifications_enabled = !baseline.notifications_enabled;
    assert_ne!(next_a, baseline);
    assert_ne!(next_b, baseline);
    assert_ne!(next_a, next_b);

    let mut client_a = connect_hello(&h.socket).await;
    let mut client_b = connect_hello(&h.socket).await;
    let barrier = Arc::new(Barrier::new(2));
    let barrier_a = Arc::clone(&barrier);
    let barrier_b = Arc::clone(&barrier);
    let expected_a = baseline.clone();
    let expected_b = baseline.clone();
    let next_a_task = next_a.clone();
    let next_b_task = next_b.clone();
    let (result_a, result_b) = tokio::join!(
        async move {
            barrier_a.wait().await;
            let response = timeout(
                TIMEOUT,
                client_a.call(Method::SettingsUpdate {
                    expected: expected_a,
                    next: next_a_task,
                }),
            )
            .await
            .expect("settings update a timed out")
            .expect("settings update a call");
            response.decode::<SettingsUpdateResult>("settings_update")
        },
        async move {
            barrier_b.wait().await;
            let response = timeout(
                TIMEOUT,
                client_b.call(Method::SettingsUpdate {
                    expected: expected_b,
                    next: next_b_task,
                }),
            )
            .await
            .expect("settings update b timed out")
            .expect("settings update b call");
            response.decode::<SettingsUpdateResult>("settings_update")
        }
    );

    let (winner, conflict) = match (result_a, result_b) {
        (Ok(winner), Err(conflict)) | (Err(conflict), Ok(winner)) => (winner, conflict),
        (Ok(_), Ok(_)) => panic!("both concurrent updates committed from one baseline"),
        (Err(a), Err(b)) => panic!("both concurrent updates failed: {a}; {b}"),
    };
    let winner_settings = winner.settings.clone();
    assert!(
        winner_settings == next_a || winner_settings == next_b,
        "winner committed unexpected settings"
    );
    assert_eq!(winner.revision, initial.revision + 1);
    match conflict {
        ProtocolError::Remote(body) => {
            assert_eq!(body.code, ErrorCode::SettingsConflict);
            assert_eq!(body.details["revision"], json!(winner.revision));
            let latest: AppSettings = serde_json::from_value(body.details["settings"].clone())
                .expect("latest settings snapshot");
            assert_eq!(latest, winner_settings);
        }
        other => panic!("expected settings_conflict, got {other}"),
    }
    assert_eq!(
        load_settings(&h.paths).expect("load committed settings"),
        winner_settings
    );

    let mut next_c = winner_settings.clone();
    next_c.language = match next_c.language {
        Language::English => Language::Russian,
        Language::Russian => Language::English,
    };
    let mut writer = connect_hello(&h.socket).await;
    let response = timeout(
        TIMEOUT,
        writer.call(Method::SettingsUpdate {
            expected: winner_settings.clone(),
            next: next_c.clone(),
        }),
    )
    .await
    .expect("third settings update timed out")
    .expect("third settings update");
    let third: SettingsUpdateResult = response
        .decode("settings_update")
        .expect("decode third settings update");
    assert_eq!(third.revision, winner.revision + 1);
    assert_eq!(third.settings, next_c);

    let after_concurrent = next_snapshot(&mut observer, &mut observer_assembler).await;
    assert_eq!(after_concurrent.revision, winner.revision);
    assert_eq!(after_concurrent.settings, winner_settings);
    assert!(after_concurrent.presets.is_empty());
    let after_third = next_snapshot(&mut observer, &mut observer_assembler).await;
    assert_eq!(after_third.revision, third.revision);
    assert_eq!(after_third.settings, next_c);
    assert!(initial.revision < after_concurrent.revision);
    assert!(after_concurrent.revision < after_third.revision);

    let mut checker = connect_hello(&h.socket).await;
    let checker_subscription = subscribe_events(&mut checker).await;
    assert!(checker_subscription.events);
    let mut checker_assembler = SnapshotAssembler::new();
    let fresh = next_snapshot(&mut checker, &mut checker_assembler).await;
    assert_eq!(fresh.revision, third.revision);
    assert_eq!(fresh.settings, next_c);
    assert!(fresh.subscriptions.is_empty());
    assert_eq!(
        load_settings(&h.paths).expect("reload committed settings"),
        next_c
    );

    h.shutdown().await;
}

#[tokio::test]
async fn multi_frame_initial_snapshot_overlaps_commit_without_loss() {
    let h = Harness::start(preload_large_subscription).await;
    let fixture = load_subscriptions(&h.paths).expect("reload large subscription fixture");
    let fixture_bytes = serde_json::to_vec(&fixture)
        .expect("serialize large subscription fixture")
        .len();
    assert!(
        fixture_bytes > MAX_FRAME_BYTES,
        "large fixture must exceed MAX_FRAME_BYTES ({MAX_FRAME_BYTES}), got {fixture_bytes}"
    );

    let mut subscriber = connect_hello(&h.socket).await;
    let mut writer_a = connect_hello(&h.socket).await;
    let mut writer_b = connect_hello(&h.socket).await;
    let subscribe_id = 77;
    let request = Request::new(
        subscribe_id,
        Method::Subscribe {
            events: true,
            logs: false,
        },
    );
    timeout(TIMEOUT, subscriber.send_request(request))
        .await
        .expect("subscribe send timed out")
        .expect("send subscribe request");

    let mut assembler = SnapshotAssembler::new();
    let first_frame = timeout(TIMEOUT, subscriber.read_raw())
        .await
        .expect("initial snapshot read timed out")
        .expect("read initial snapshot frame")
        .expect("initial snapshot part frame");
    let (initial_revision, part_count) = match &first_frame {
        RawFrame::Event(Event::SnapshotPart {
            revision,
            part_index,
            part_count,
            ..
        }) => {
            assert_eq!(*part_index, 0);
            assert!(
                *part_count > 1,
                "large fixture must span multiple frames, got {part_count}"
            );
            (*revision, *part_count)
        }
        other => panic!("expected initial snapshot part, got {other:?}"),
    };
    let first_event = match first_frame {
        RawFrame::Event(event) => event,
        _ => unreachable!("checked snapshot part above"),
    };
    assert!(
        assembler
            .apply_event(&first_event)
            .expect("valid first snapshot part")
            .is_none()
    );

    let preset_a = Preset::from_rules("overlap-preset-a", "created during initial snapshot a", &[]);
    let preset_b = Preset::from_rules("overlap-preset-b", "created during initial snapshot b", &[]);
    let barrier = Arc::new(Barrier::new(2));
    let barrier_a = Arc::clone(&barrier);
    let barrier_b = Arc::clone(&barrier);
    let (result_a, result_b) = tokio::join!(
        async move {
            barrier_a.wait().await;
            let response = timeout(
                TIMEOUT,
                writer_a.call(Method::PresetSave { preset: preset_a }),
            )
            .await
            .expect("preset save a timed out")
            .expect("preset save a succeeded");
            response.decode::<MutationResult>("preset_save")
        },
        async move {
            barrier_b.wait().await;
            let response = timeout(
                TIMEOUT,
                writer_b.call(Method::PresetSave { preset: preset_b }),
            )
            .await
            .expect("preset save b timed out")
            .expect("preset save b succeeded");
            response.decode::<MutationResult>("preset_save")
        }
    );
    let mutation_a = result_a.expect("decode preset save a");
    let mutation_b = result_b.expect("decode preset save b");
    let (earlier, later, earlier_preset) = if mutation_a.revision < mutation_b.revision {
        (mutation_a, mutation_b, "overlap-preset-a")
    } else {
        (mutation_b, mutation_a, "overlap-preset-b")
    };
    assert_eq!(earlier.revision, initial_revision + 1);
    assert_eq!(later.revision, earlier.revision + 1);

    let mut initial_snapshot = None;
    let subscribe_result;
    loop {
        let frame = timeout(TIMEOUT, subscriber.read_raw())
            .await
            .expect("initial snapshot remainder timed out")
            .expect("read initial snapshot remainder")
            .expect("frame before subscribe response");
        match frame {
            RawFrame::Event(event) => {
                let commit = matches!(&event, Event::SnapshotCommit { .. });
                let completed = assembler
                    .apply_event(&event)
                    .expect("valid initial snapshot event");
                if commit {
                    initial_snapshot =
                        Some(completed.expect("complete initial snapshot on commit"));
                } else {
                    assert!(completed.is_none());
                }
            }
            RawFrame::Response(response) => {
                assert_eq!(response.id, subscribe_id);
                subscribe_result = response
                    .decode::<SubscribeResult>("subscribe")
                    .expect("decode subscribe result");
                break;
            }
            other => panic!("unexpected frame during initial snapshot: {other:?}"),
        }
    }
    let initial_snapshot = initial_snapshot.expect("initial snapshot commit received");
    assert!(subscribe_result.events);
    assert!(!subscribe_result.logs);
    assert!(part_count > 1);

    let expected_settings = h.settings.clone();
    let assert_snapshot = move |snapshot: &WorkspaceSnapshot, revision: u64, presets: &[&str]| {
        assert_eq!(snapshot.revision, revision);
        assert_eq!(snapshot.settings, expected_settings);
        assert_eq!(snapshot.subscriptions.len(), 1);
        assert_large_subscription_nodes(&snapshot.subscriptions[0]);
        assert!(snapshot.manual_nodes.is_empty());
        let names: Vec<&str> = snapshot
            .presets
            .iter()
            .map(|preset| preset.name.as_str())
            .collect();
        assert_eq!(names, presets);
    };
    assert_snapshot(&initial_snapshot, initial_revision, &[]);

    let after_first = next_snapshot(&mut subscriber, &mut assembler).await;
    assert_snapshot(&after_first, earlier.revision, &[earlier_preset]);

    let after_second = next_snapshot(&mut subscriber, &mut assembler).await;
    assert_snapshot(
        &after_second,
        later.revision,
        &["overlap-preset-a", "overlap-preset-b"],
    );

    h.shutdown().await;
}

#[tokio::test]
async fn stalled_subscriber_closes_while_healthy_peer_continues_and_fresh_resyncs() {
    let h = Harness::start(|_| {}).await;

    let mut mutator = connect_hello(&h.socket).await;
    let mut stalled = connect_hello(&h.socket).await;
    let stalled_subscription = subscribe_events(&mut stalled).await;
    assert!(stalled_subscription.events);

    let mut healthy = connect_hello(&h.socket).await;
    let healthy_subscription = subscribe_events(&mut healthy).await;
    assert!(healthy_subscription.events);
    let target_revision = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(Notify::new());
    let target_task = Arc::clone(&target_revision);
    let stop_task = Arc::clone(&stop);
    let healthy_task = tokio::spawn(async move {
        let mut assembler = SnapshotAssembler::new();
        let mut last: Option<u64> = None;
        loop {
            let goal = target_task.load(Ordering::SeqCst);
            if goal != 0 && last.is_some_and(|revision| revision >= goal) {
                break;
            }
            let snapshot = tokio::select! {
                snapshot = next_snapshot(&mut healthy, &mut assembler) => snapshot,
                _ = stop_task.notified() => {
                    let goal = target_task.load(Ordering::SeqCst);
                    if goal != 0 && last.is_some_and(|revision| revision >= goal) {
                        break;
                    }
                    continue;
                }
            };
            if let Some(previous) = last {
                assert_eq!(
                    snapshot.revision,
                    previous + 1,
                    "healthy subscriber saw revision {} after {previous}",
                    snapshot.revision
                );
            } else {
                assert_eq!(
                    snapshot.revision, 0,
                    "healthy subscriber first snapshot must be revision 0"
                );
            }
            last = Some(snapshot.revision);
        }
        last.expect("healthy subscriber received snapshots")
    });

    let mut current = h.settings.clone();
    let mut last_revision = 0u64;
    for index in 0..STALL_MUTATIONS {
        let mut next = current.clone();
        next.language = if index % 2 == 0 {
            Language::Russian
        } else {
            Language::English
        };
        let response = timeout(
            TIMEOUT,
            mutator.call(Method::SettingsUpdate {
                expected: current.clone(),
                next: next.clone(),
            }),
        )
        .await
        .expect("settings update timed out")
        .expect("settings update succeeded");
        let result: SettingsUpdateResult = response
            .decode("settings_update")
            .expect("decode settings update");
        assert_eq!(result.revision, last_revision + 1);
        assert_eq!(result.settings, next);
        last_revision = result.revision;
        current = result.settings;
    }

    target_revision.store(last_revision, Ordering::SeqCst);
    stop.notify_one();
    let healthy_last_revision = timeout(Duration::from_secs(15), healthy_task)
        .await
        .expect("healthy subscriber task timed out")
        .expect("healthy subscriber task failed");
    assert_eq!(healthy_last_revision, last_revision);

    let mut drained_frames = 0usize;
    timeout(Duration::from_secs(15), async {
        loop {
            match stalled.read_raw().await {
                Ok(Some(_)) => drained_frames += 1,
                Ok(None) => break,
                Err(ProtocolError::UnexpectedEof) | Err(ProtocolError::Io(_)) => break,
                Err(other) => panic!("unexpected error draining stalled subscriber: {other}"),
            }
        }
    })
    .await
    .expect("stalled subscriber was not closed");
    assert!(
        drained_frames > 0,
        "stalled subscriber should have received buffered stream frames"
    );
    let diagnostics = h.diagnostics();
    assert!(
        diagnostics.contains("closing stalled event subscription"),
        "stalled subscriber must close on lagged broadcast, not write timeout: {diagnostics}"
    );

    let status_response = timeout(TIMEOUT, mutator.call(Method::DaemonStatus))
        .await
        .expect("status timeout")
        .expect("status after stalled close");
    let status: DaemonStatus = status_response
        .decode("daemon_status")
        .expect("decode daemon status");
    assert_eq!(status.pid, h.pid());

    let mut fresh = connect_hello(&h.socket).await;
    let fresh_subscription = subscribe_events(&mut fresh).await;
    assert!(fresh_subscription.events);
    let mut fresh_assembler = SnapshotAssembler::new();
    let fresh_snapshot = next_snapshot(&mut fresh, &mut fresh_assembler).await;
    assert_eq!(fresh_snapshot.revision, last_revision);
    assert_eq!(fresh_snapshot.settings, current);

    let snapshot_response = timeout(TIMEOUT, fresh.call(Method::WorkspaceSnapshot))
        .await
        .expect("workspace snapshot timeout")
        .expect("workspace snapshot succeeded");
    let snapshot_result: WorkspaceSnapshotResult = snapshot_response
        .decode("workspace_snapshot")
        .expect("decode workspace snapshot");
    assert_eq!(snapshot_result.revision, last_revision);
    let resynced = next_snapshot(&mut fresh, &mut fresh_assembler).await;
    assert_eq!(resynced.revision, last_revision);
    assert_eq!(resynced.settings, current);

    let mut next = current.clone();
    next.language = match next.language {
        Language::English => Language::Russian,
        Language::Russian => Language::English,
    };
    let response = timeout(
        TIMEOUT,
        mutator.call(Method::SettingsUpdate {
            expected: current.clone(),
            next: next.clone(),
        }),
    )
    .await
    .expect("post-resync update timed out")
    .expect("post-resync update succeeded");
    let after_resync: SettingsUpdateResult = response
        .decode("settings_update")
        .expect("decode post-resync update");
    assert_eq!(after_resync.revision, last_revision + 1);
    let delivered = next_snapshot(&mut fresh, &mut fresh_assembler).await;
    assert_eq!(delivered.revision, after_resync.revision);
    assert_eq!(delivered.settings, next);

    h.shutdown().await;
}

#[tokio::test]
async fn corrupt_collections_report_errors_and_collection_reset_repairs_them() {
    const BROKEN_SETTINGS: &[u8] = b"not toml [";
    const BROKEN_ROUTING: &[u8] = b"{corrupt json";
    let healthy_subscription = Subscription::new_from_file("healthy", "https://example.invalid/sub");
    let h = Harness::start(|paths| {
        save_subscriptions(paths, std::slice::from_ref(&healthy_subscription))
            .expect("save healthy subscriptions fixture");
        std::fs::write(paths.settings_path(), BROKEN_SETTINGS)
            .expect("write corrupt settings fixture");
        std::fs::write(paths.routing_rules_path(), BROKEN_ROUTING)
            .expect("write corrupt routing rules fixture");
    })
    .await;
    let healthy_subscriptions_bytes =
        std::fs::read(h.paths.subscriptions_path()).expect("read healthy subscriptions fixture");

    let mut client = connect_hello(&h.socket).await;
    let subscribed = subscribe_events(&mut client).await;
    assert!(subscribed.events);
    let mut assembler = SnapshotAssembler::new();
    let initial = next_snapshot(&mut client, &mut assembler).await;
    assert_eq!(initial.revision, 0);
    assert_eq!(initial.settings, AppSettings::default());
    assert_eq!(initial.routing_rules, RoutingRuleSet::default());
    assert_eq!(initial.subscriptions, vec![healthy_subscription]);
    assert_eq!(initial.load_errors.len(), 2);
    assert!(
        initial
            .load_errors
            .iter()
            .any(|error| error.collection == Collection::Settings),
        "missing settings load error: {:?}",
        initial.load_errors
    );
    assert!(
        initial
            .load_errors
            .iter()
            .any(|error| error.collection == Collection::RoutingRules),
        "missing routing rules load error: {:?}",
        initial.load_errors
    );
    assert_eq!(
        std::fs::read(h.paths.settings_path()).unwrap(),
        BROKEN_SETTINGS
    );
    assert_eq!(
        std::fs::read(h.paths.routing_rules_path()).unwrap(),
        BROKEN_ROUTING
    );

    let response = timeout(
        TIMEOUT,
        client.call(Method::CollectionReset {
            collection: Collection::Subscriptions,
        }),
    )
    .await
    .expect("healthy reset timed out")
    .expect("healthy reset reply");
    let error = response
        .decode::<MutationResult>("collection_reset")
        .expect_err("healthy collection reset must be rejected");
    let ProtocolError::Remote(body) = error else {
        panic!("expected remote rejection, got {error:?}");
    };
    assert_eq!(body.code, ErrorCode::ValidationFailed);
    assert!(!body.message.is_empty());
    assert_eq!(
        std::fs::read(h.paths.subscriptions_path()).expect("healthy subscriptions preserved"),
        healthy_subscriptions_bytes
    );
    assert!(
        !h.paths
            .data_dir()
            .join("subscriptions.json.corrupt")
            .exists(),
        "rejected reset must not create a backup"
    );

    let response = timeout(
        TIMEOUT,
        client.call(Method::CollectionReset {
            collection: Collection::Settings,
        }),
    )
    .await
    .expect("settings reset timed out")
    .expect("settings reset reply");
    let reset: MutationResult = response
        .decode("collection_reset")
        .expect("decode settings reset");
    let after_settings = next_snapshot(&mut client, &mut assembler).await;
    assert_eq!(after_settings.revision, reset.revision);
    assert!(
        after_settings
            .load_errors
            .iter()
            .all(|error| error.collection != Collection::Settings)
    );
    assert!(
        after_settings
            .load_errors
            .iter()
            .any(|error| error.collection == Collection::RoutingRules)
    );
    assert_eq!(
        std::fs::read(h.paths.config_dir().join("settings.toml.corrupt")).unwrap(),
        BROKEN_SETTINGS
    );
    assert_eq!(
        std::fs::read(h.paths.routing_rules_path()).unwrap(),
        BROKEN_ROUTING
    );

    let repaired_settings_bytes = std::fs::read(h.paths.settings_path()).ok();
    let response = timeout(
        TIMEOUT,
        client.call(Method::CollectionReset {
            collection: Collection::Settings,
        }),
    )
    .await
    .expect("stale settings reset timed out")
    .expect("stale settings reset reply");
    let error = response
        .decode::<MutationResult>("collection_reset")
        .expect_err("stale reset of a repaired collection must be rejected");
    let ProtocolError::Remote(body) = error else {
        panic!("expected remote rejection, got {error:?}");
    };
    assert_eq!(body.code, ErrorCode::ValidationFailed);
    assert_eq!(
        std::fs::read(h.paths.settings_path()).ok(),
        repaired_settings_bytes,
        "repaired settings state must be preserved"
    );
    assert!(
        !h.paths
            .config_dir()
            .join("settings.toml.corrupt.1")
            .exists(),
        "stale reset must not create another backup"
    );

    let response = timeout(
        TIMEOUT,
        client.call(Method::CollectionReset {
            collection: Collection::RoutingRules,
        }),
    )
    .await
    .expect("routing rules reset timed out")
    .expect("routing rules reset reply");
    let reset: MutationResult = response
        .decode("collection_reset")
        .expect("decode routing rules reset");
    let after_routing = next_snapshot(&mut client, &mut assembler).await;
    assert_eq!(after_routing.revision, reset.revision);
    assert!(
        after_routing.load_errors.is_empty(),
        "unexpected load errors: {:?}",
        after_routing.load_errors
    );
    assert_eq!(after_routing.settings, AppSettings::default());
    assert_eq!(after_routing.routing_rules, RoutingRuleSet::default());
    assert_eq!(
        std::fs::read(h.paths.data_dir().join("routing_rules.json.corrupt")).unwrap(),
        BROKEN_ROUTING
    );
    assert!(
        load_routing_rules(&h.paths).unwrap().rules().is_empty(),
        "routing reset must persist an empty rule set"
    );

    h.shutdown().await;
}

#[tokio::test]
async fn privilege_probe_reports_fields_and_user_grant_fails_without_elevation() {
    let h = Harness::start(|_| {}).await;
    let mut client = connect_hello(&h.socket).await;

    let response = timeout(TIMEOUT, client.call(Method::ProbePrivileges))
        .await
        .expect("privilege probe timed out")
        .expect("privilege probe reply");
    let report: PrivilegesReport = response
        .decode("probe_privileges")
        .expect("decode privileges report");
    assert!(report.helper_path.is_absolute());
    assert!(report.antidpi_path.is_absolute());

    let fake_backend = h.root.join("fake-backend");
    std::fs::write(&fake_backend, b"#!/bin/sh\n").expect("write fake backend");
    std::fs::set_permissions(&fake_backend, std::fs::Permissions::from_mode(0o755))
        .expect("mark fake backend executable");
    let mut next = h.settings.clone();
    next.backend.binary_path = Some(fake_backend);
    let response = timeout(
        TIMEOUT,
        client.call(Method::SettingsUpdate {
            expected: h.settings.clone(),
            next,
        }),
    )
    .await
    .expect("settings update timed out")
    .expect("settings update reply");
    let _: SettingsUpdateResult = response
        .decode("settings_update")
        .expect("decode settings update");

    let response = timeout(TIMEOUT, client.call(Method::PrivilegeGrant))
        .await
        .expect("privilege grant reply timed out")
        .expect("privilege grant reply");
    let error = response
        .decode::<PrivilegesReport>("privilege_grant")
        .expect_err("grant must refuse without elevating");
    let ProtocolError::Remote(body) = error else {
        panic!("expected remote refusal, got {error:?}");
    };
    assert_eq!(body.code, ErrorCode::ValidationFailed);
    assert!(!body.message.is_empty());

    h.shutdown().await;
}

#[tokio::test]
async fn readiness_stopping_datagrams_and_shutdown_cleanup() {
    let mut h = Harness::start(|_| {}).await;
    assert!(h.socket.exists());
    assert!(h.pid_file.exists());

    h.signal(libc::SIGTERM);
    h.await_stopping().await;
    let _status = timeout(Duration::from_secs(15), h.child.wait())
        .await
        .expect("daemon exit timed out")
        .expect("wait daemon");
    h.reaped = true;
    assert!(!h.socket.exists(), "socket must be removed after SIGTERM");
    assert!(
        !h.pid_file.exists(),
        "pid file must be removed after SIGTERM"
    );
}

const FOREIGN_UID: u32 = 65534;
const FOREIGN_GID: u32 = 65534;

fn unix_socket_address(socket: &Path) -> (libc::sockaddr_un, libc::socklen_t) {
    let bytes = socket.as_os_str().as_bytes();
    assert!(!bytes.contains(&0), "socket path contains NUL");
    // SAFETY: sockaddr_un is a plain C socket address struct; all-zero bytes are valid.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    assert!(
        bytes.len() < addr.sun_path.len(),
        "socket path does not fit sockaddr_un: {socket:?}"
    );
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (slot, byte) in addr.sun_path.iter_mut().zip(bytes) {
        *slot = *byte as libc::c_char;
    }
    let len = std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1;
    (addr, len as libc::socklen_t)
}

fn last_errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn write_all_fd(fd: libc::c_int, bytes: &[u8]) -> bool {
    let mut offset = 0usize;
    while offset < bytes.len() {
        let written = unsafe {
            libc::write(
                fd,
                bytes[offset..].as_ptr().cast::<libc::c_void>(),
                bytes.len() - offset,
            )
        };
        if written > 0 {
            offset += written as usize;
        } else if written < 0 && last_errno() == libc::EINTR {
            continue;
        } else {
            return false;
        }
    }
    true
}

fn child_fail(report_fd: libc::c_int, kind: u8, errno: i32) -> ! {
    let mut report = [0u8; 9];
    report[0] = kind;
    report[1..5].copy_from_slice(&(errno as u32).to_le_bytes());
    let _ = write_all_fd(report_fd, &report);
    unsafe { libc::_exit(1) }
}

fn guest_connect_child(
    report_fd: libc::c_int,
    addr: &libc::sockaddr_un,
    addr_len: libc::socklen_t,
    uid: u32,
    gid: u32,
    request: &[u8],
) -> ! {
    let flags = unsafe { libc::fcntl(report_fd, libc::F_GETFL) };
    if flags >= 0 {
        unsafe { libc::fcntl(report_fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) };
    }
    if unsafe { libc::setgroups(0, std::ptr::null::<libc::gid_t>()) } != 0 {
        child_fail(report_fd, b'D', last_errno());
    }
    if unsafe { libc::setgid(gid) } != 0 {
        child_fail(report_fd, b'G', last_errno());
    }
    if unsafe { libc::setuid(uid) } != 0 {
        child_fail(report_fd, b'U', last_errno());
    }
    let euid = unsafe { libc::geteuid() };
    let egid = unsafe { libc::getegid() };
    if euid != uid || egid != gid {
        child_fail(report_fd, b'I', 0);
    }

    let socket = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if socket < 0 {
        child_fail(report_fd, b'S', last_errno());
    }
    let rc = unsafe {
        libc::connect(
            socket,
            addr as *const libc::sockaddr_un as *const libc::sockaddr,
            addr_len,
        )
    };
    if rc != 0 {
        let errno = last_errno();
        unsafe { libc::close(socket) };
        child_fail(report_fd, b'E', errno);
    }

    let mut witness = [0u8; 9];
    witness[0] = b'C';
    witness[1..5].copy_from_slice(&euid.to_le_bytes());
    witness[5..9].copy_from_slice(&egid.to_le_bytes());
    if !write_all_fd(report_fd, &witness) {
        unsafe { libc::_exit(1) };
    }

    let _ = write_all_fd(socket, request);

    let timeout = libc::timeval {
        tv_sec: 5,
        tv_usec: 0,
    };
    unsafe {
        libc::setsockopt(
            socket,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            &timeout as *const libc::timeval as *const libc::c_void,
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        );
    }

    let mut buf = [0u8; 4096];
    let mut total = 0u64;
    let (kind, errno) = loop {
        let read = unsafe {
            libc::recv(
                socket,
                buf.as_mut_ptr().cast::<libc::c_void>(),
                buf.len(),
                0,
            )
        };
        if read > 0 {
            total += read as u64;
            continue;
        }
        if read == 0 {
            break (b'E', 0);
        }
        let errno = last_errno();
        if errno == libc::EINTR {
            continue;
        }
        let kind = if errno == libc::ECONNRESET || errno == libc::EPIPE {
            b'R'
        } else if errno == libc::EAGAIN || errno == libc::EWOULDBLOCK {
            b'T'
        } else {
            b'X'
        };
        break (kind, errno);
    };

    let mut result = [0u8; 13];
    result[0] = kind;
    result[1..9].copy_from_slice(&total.to_le_bytes());
    result[9..13].copy_from_slice(&errno.to_le_bytes());
    let _ = write_all_fd(report_fd, &result);
    unsafe {
        libc::close(socket);
        libc::close(report_fd);
        libc::_exit(0);
    }
}

struct GuestAttempt {
    kind: u8,
    uid: u32,
    gid: u32,
    errno: i32,
    outcome: Option<(u8, u64, i32)>,
}

async fn read_guest_attempt(stream: &mut UnixStream) -> std::io::Result<GuestAttempt> {
    let mut witness = [0u8; 9];
    stream.read_exact(&mut witness).await?;
    let kind = witness[0];
    let first = u32::from_le_bytes(witness[1..5].try_into().unwrap());
    let second = u32::from_le_bytes(witness[5..9].try_into().unwrap());
    if kind != b'C' {
        return Ok(GuestAttempt {
            kind,
            uid: 0,
            gid: 0,
            errno: first as i32,
            outcome: None,
        });
    }
    let mut result = [0u8; 13];
    stream.read_exact(&mut result).await?;
    let outcome_kind = result[0];
    let bytes = u64::from_le_bytes(result[1..9].try_into().unwrap());
    let errno = i32::from_le_bytes(result[9..13].try_into().unwrap());
    Ok(GuestAttempt {
        kind,
        uid: first,
        gid: second,
        errno: 0,
        outcome: Some((outcome_kind, bytes, errno)),
    })
}

fn wait_child(pid: libc::pid_t) -> i32 {
    let mut status = 0;
    let rc = unsafe { libc::waitpid(pid, &mut status, 0) };
    assert_eq!(
        rc,
        pid,
        "waitpid {pid}: {}",
        std::io::Error::last_os_error()
    );
    status
}

fn kill_and_reap(pid: libc::pid_t) {
    unsafe { libc::kill(pid, libc::SIGKILL) };
    wait_child(pid);
}

#[tokio::test]
#[ignore = "requires root with V2RAY_RS_ISOLATED_GUEST=1"]
async fn foreign_uid_is_rejected_after_socket_connect() {
    assert_eq!(
        std::env::var("V2RAY_RS_ISOLATED_GUEST").as_deref(),
        Ok("1"),
        "requires root with V2RAY_RS_ISOLATED_GUEST=1"
    );
    let owner_uid = unsafe { libc::geteuid() };
    assert_eq!(owner_uid, 0, "root EUID required, got {owner_uid}");

    let h = Harness::start(|_| {}).await;
    let initial_mode = std::fs::metadata(&h.socket)
        .expect("socket metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        initial_mode, 0o600,
        "user daemon socket must start private to its owner"
    );

    let mut control = connect_hello(&h.socket).await;
    let response = timeout(TIMEOUT, control.call(Method::DaemonStatus))
        .await
        .expect("positive control status timed out")
        .expect("positive control status succeeded");
    let control_status: DaemonStatus = response
        .decode("daemon_status")
        .expect("decode positive control status");
    assert_eq!(control_status.daemon_uid, owner_uid);
    drop(control);

    std::fs::set_permissions(&h.root, std::fs::Permissions::from_mode(0o711))
        .expect("make fixture parent traversable");
    std::fs::set_permissions(&h.socket, std::fs::Permissions::from_mode(0o666))
        .expect("make fixture socket connectable by guest uid");

    let (addr, addr_len) = unix_socket_address(&h.socket);
    let request = Request::new(
        1,
        Method::Hello(HelloRequest::new("foreign-uid-guest", Vec::new())),
    );
    let request_bytes = encode_frame(&Frame::Request(request)).expect("encode valid hello frame");
    let (mut report_parent, child_end) = UnixStream::pair().expect("socket pair for guest report");
    let child_fd = child_end.as_raw_fd();
    let pid = unsafe { libc::fork() };
    assert!(
        pid >= 0,
        "fork guest witness: {}",
        std::io::Error::last_os_error()
    );
    if pid == 0 {
        guest_connect_child(
            child_fd,
            &addr,
            addr_len,
            FOREIGN_UID,
            FOREIGN_GID,
            &request_bytes,
        );
    }
    drop(child_end);

    let attempt = match timeout(TIMEOUT, read_guest_attempt(&mut report_parent)).await {
        Ok(Ok(attempt)) => attempt,
        Ok(Err(err)) => {
            kill_and_reap(pid);
            panic!("guest report failed: {err}");
        }
        Err(_) => {
            kill_and_reap(pid);
            panic!("guest child did not report within timeout");
        }
    };
    let status = wait_child(pid);
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        "guest child status {status}"
    );
    assert_eq!(
        attempt.kind, b'C',
        "guest failed before connect: kind={} errno={}",
        attempt.kind as char, attempt.errno
    );
    assert_eq!(attempt.uid, FOREIGN_UID, "guest witness uid mismatch");
    assert_eq!(attempt.gid, FOREIGN_GID, "guest witness gid mismatch");
    let (outcome, response_bytes, outcome_errno) =
        attempt.outcome.expect("connected guest outcome report");
    assert_eq!(
        response_bytes, 0,
        "unauthorized peer received response bytes (outcome={}, errno={outcome_errno})",
        outcome as char
    );
    assert!(
        outcome == b'E' || outcome == b'R',
        "unauthorized peer did not observe EOF or reset: outcome={} errno={outcome_errno}",
        outcome as char
    );

    let expected_rejection = format!(
        "reject peer pid {pid} uid {FOREIGN_UID}: peer uid {FOREIGN_UID} is not the socket owner uid {owner_uid}"
    );
    let mut logs = String::new();
    for _ in 0..100 {
        logs = h.diagnostics();
        if logs.contains(&expected_rejection) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        logs.contains(&expected_rejection),
        "missing daemon rejection log {expected_rejection:?}: {logs}"
    );

    let mut same_uid = connect_hello(&h.socket).await;
    let response = timeout(TIMEOUT, same_uid.call(Method::DaemonStatus))
        .await
        .expect("same-uid status timed out")
        .expect("same-uid status succeeded");
    let same_status: DaemonStatus = response
        .decode("daemon_status")
        .expect("decode same-uid status");
    assert_eq!(same_status.daemon_uid, owner_uid);
    assert_eq!(same_status.pid, h.pid());
    drop(same_uid);

    h.shutdown().await;
}
