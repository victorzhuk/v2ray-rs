use std::ffi::OsString;
use std::fs::{self, File};
use std::net::TcpListener;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use tempfile::TempDir;
use v2ray_rs_core::models::{
    AppSettings, BackendConfig, BackendType, HealthCheckSettings, ManualNode, Preset, ProxyNode,
    RealDelaySettings, TransportSettings, TunConfig, VlessConfig,
};
use v2ray_rs_core::persistence::{AppPaths, SINGBOX_ROUTE_TABLE, save_manual_nodes, save_settings};
use v2ray_rs_core::profile::AppProfile;
use v2ray_rs_protocol::{
    ClientConnection, DaemonStatus, ErrorCode, Event, ExpectedIdentity, HelloRequest, Method,
    PROTOCOL_VERSION, PrivilegesReport, ProcessState, ProtocolError, RecoveryKind, RecoveryState,
    SessionStatus, SubscribeResult, call, connect, hello, read_event, read_log, verify_identity,
};

const MALFORMED_TUN_JOURNAL: &[u8] = b"{ not a valid tun session journal";
const BURST_LINES: u32 = 60_000;
const ISOLATED_GUEST_ENV: &str = "V2RAY_RS_ISOLATED_GUEST";
const ISOLATED_HOST_NETNS_ENV: &str = "V2RAY_RS_ISOLATED_HOST_NETNS_INODE";
const GUEST_TEST_NAME: &str = "guest_real_recovery_clears_failed_shutdown_gate";
const REAL_IP: &str = "/usr/bin/ip";
const REAL_PKEXEC: &str = "/usr/bin/pkexec";
const REAL_UNSHARE: &str = "/usr/bin/unshare";
const MANAGED_NETCTL: &str = "/usr/local/lib/v2ray-rs/v2ray-rs-netctl";
const GUEST_CHILD_TIMEOUT: Duration = Duration::from_secs(180);
const GUEST_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
const WITNESS_RULE_PREF: u32 = 4242;
const WITNESS_ROUTE: &str = "198.51.100.0/24";

const FAKE_BACKEND: &str = r#"#!/bin/sh
case "${1:-}" in
  version)
    printf 'sing-box version 1.13.0\n'
    exit 0
    ;;
  check)
    exit 0
    ;;
  run)
    if [ -n "${FAKE_BACKEND_PID_FILE:-}" ]; then
      printf '%s\n' "$$" > "$FAKE_BACKEND_PID_FILE"
    fi
    trap 'exit 0' TERM INT
    burst="${FAKE_BACKEND_BURST:-0}"
    if [ "$burst" -gt 0 ]; then
      yes 'fake-backend burst line' | head -n "$burst" || true
    fi
    while :; do
      sleep 0.05
    done
    ;;
esac
exit 1
"#;

const FAKE_HELPER: &str = r#"#!/bin/sh
printf '%s %s\n' "$0" "$*" >> "${FAKE_HELPER_LOG:?}"
exit 1
"#;

type Client = ClientConnection;

struct Fixture {
    root: TempDir,
    paths: AppPaths,
    pid_file: PathBuf,
    socket: PathBuf,
    notify_path: PathBuf,
    notify: tokio::net::UnixDatagram,
    backend_pid_file: PathBuf,
    helper_log: PathBuf,
    _socks_listener: TcpListener,
    daemon: Option<Child>,
}

impl Fixture {
    fn new(malformed_tun_journal: bool) -> Self {
        let root = tempfile::tempdir().expect("create fixture root");
        let paths = AppPaths::for_profile_in(AppProfile::Test, root.path());
        paths.ensure_dirs().expect("create workspace dirs");

        let bin_dir = root.path().join("bin");
        fs::create_dir_all(&bin_dir).expect("create fixture bin dir");
        let fake_binary = bin_dir.join("sing-box");
        write_script(&fake_binary, FAKE_BACKEND);
        let helper_log = root.path().join("helper-calls.log");
        write_script(&bin_dir.join("v2ray-rs-netctl"), FAKE_HELPER);
        write_script(&bin_dir.join("v2ray-rs-antidpi"), FAKE_HELPER);

        let socks_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind fixture socks port");
        let socks_port = socks_listener
            .local_addr()
            .expect("fixture socks addr")
            .port();

        let settings = AppSettings {
            backend: BackendConfig {
                backend_type: BackendType::SingBox,
                binary_path: Some(fake_binary),
                ..BackendConfig::default()
            },
            socks_port,
            http_port: if socks_port == 1081 { 1082 } else { 1081 },
            auto_update_subscriptions: false,
            auto_update_geodata: false,
            health_check: HealthCheckSettings {
                enabled: false,
                ..HealthCheckSettings::default()
            },
            real_delay: RealDelaySettings {
                enabled: false,
                ..RealDelaySettings::default()
            },
            tun: TunConfig {
                interface_name: "tun0".into(),
                ..TunConfig::default()
            },
            ..AppSettings::default()
        };
        save_settings(&paths, &settings).expect("save fixture settings");

        let node = ProxyNode::Vless(VlessConfig {
            address: "127.0.0.1".into(),
            port: 443,
            uuid: "11111111-1111-4111-8111-111111111111".into(),
            encryption: None,
            flow: None,
            transport: TransportSettings::Tcp,
            tls: None,
            remark: Some("fixture".into()),
        });
        save_manual_nodes(&paths, &[ManualNode::new(node)]).expect("save fixture manual node");

        if malformed_tun_journal {
            fs::write(paths.tun_session_path(), MALFORMED_TUN_JOURNAL)
                .expect("write malformed TUN journal");
        }

        let socket = paths.daemon_socket_path().to_path_buf();
        let notify_path = root.path().join("notify.sock");
        let notify = tokio::net::UnixDatagram::bind(&notify_path).expect("bind notify socket");

        Self {
            pid_file: root.path().join("v2ray-rsd.pid"),
            backend_pid_file: root.path().join("backend.pid"),
            helper_log,
            root,
            paths,
            socket,
            notify_path,
            notify,
            _socks_listener: socks_listener,
            daemon: None,
        }
    }

    fn start_daemon(&mut self, burst_lines: u32) {
        assert!(self.daemon.is_none(), "daemon already running");
        let bin_dir = self.root.path().join("bin");
        let mut path_env = OsString::from(bin_dir.as_os_str());
        if let Some(old) = std::env::var_os("PATH") {
            path_env.push(":");
            path_env.push(old);
        }
        let stdout =
            File::create(self.root.path().join("daemon.stdout")).expect("create daemon stdout log");
        let stderr =
            File::create(self.root.path().join("daemon.stderr")).expect("create daemon stderr log");
        let child = Command::new(env!("CARGO_BIN_EXE_v2ray-rsd"))
            .arg("--profile")
            .arg("test")
            .arg("--config-dir")
            .arg(self.paths.config_dir())
            .arg("--data-dir")
            .arg(self.paths.data_dir())
            .arg("--cache-dir")
            .arg(self.paths.cache_dir())
            .arg("--runtime-dir")
            .arg(self.paths.runtime_dir())
            .arg("--state-dir")
            .arg(self.paths.state_dir())
            .arg("--socket")
            .arg(&self.socket)
            .arg("--pid-file")
            .arg(&self.pid_file)
            .arg("--log-level")
            .arg("warn")
            .env("NOTIFY_SOCKET", &self.notify_path)
            .env("FAKE_BACKEND_PID_FILE", &self.backend_pid_file)
            .env("FAKE_BACKEND_BURST", burst_lines.to_string())
            .env("FAKE_HELPER_LOG", &self.helper_log)
            .env("PATH", path_env)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .process_group(0)
            .spawn()
            .expect("spawn v2ray-rsd");
        self.daemon = Some(child);
    }

    fn daemon_pid(&self) -> u32 {
        self.daemon.as_ref().expect("daemon child").id()
    }

    fn signal_daemon(&self, signal: i32) {
        let pid = self.daemon_pid();
        let rc = unsafe { libc::kill(pid as i32, signal) };
        assert_eq!(
            rc,
            0,
            "kill({pid}, {signal}) failed: {}",
            std::io::Error::last_os_error()
        );
    }

    fn output(&self) -> String {
        let stdout = fs::read_to_string(self.root.path().join("daemon.stdout")).unwrap_or_default();
        let stderr = fs::read_to_string(self.root.path().join("daemon.stderr")).unwrap_or_default();
        format!("daemon stdout:\n{stdout}\ndaemon stderr:\n{stderr}")
    }

    async fn expect_notify(&self, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                panic!(
                    "timed out waiting for notify `{expected}`\n{}",
                    self.output()
                );
            };
            let mut buf = [0u8; 128];
            match tokio::time::timeout(remaining, self.notify.recv(&mut buf)).await {
                Ok(Ok(n)) => {
                    let message = String::from_utf8_lossy(&buf[..n]);
                    if message == expected {
                        return;
                    }
                }
                Ok(Err(error)) => panic!("notify recv failed: {error}"),
                Err(_) => {
                    panic!(
                        "timed out waiting for notify `{expected}`\n{}",
                        self.output()
                    );
                }
            }
        }
    }

    async fn wait_exit(&mut self, limit: Duration) -> ExitStatus {
        let deadline = Instant::now() + limit;
        loop {
            let status = match self.daemon.as_mut() {
                Some(child) => child.try_wait().expect("poll daemon child"),
                None => panic!("daemon child already reaped"),
            };
            if let Some(status) = status {
                self.daemon = None;
                return status;
            }
            if Instant::now() >= deadline {
                panic!("daemon did not exit within {limit:?}\n{}", self.output());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn connect_client(&self) -> (Client, v2ray_rs_protocol::HelloResponse) {
        let mut client = tokio::time::timeout(Duration::from_secs(10), connect(&self.socket))
            .await
            .expect("timed out connecting to daemon")
            .expect("connect to daemon socket");
        let response = tokio::time::timeout(
            Duration::from_secs(10),
            hello(
                &mut client,
                HelloRequest::new("service-test", vec!["events".into(), "logs".into()]),
            ),
        )
        .await
        .expect("timed out during hello")
        .expect("hello failed");
        (client, response)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(mut child) = self.daemon.take() {
            let pid = child.id();
            let pgid = pid as libc::pid_t;
            unsafe {
                libc::kill(pid as i32, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Ok(None) => {
                        unsafe {
                            libc::kill(-pgid, libc::SIGKILL);
                        }
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
    }
}

fn write_script(path: &Path, body: &str) {
    fs::write(path, body).expect("write fixture script");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .expect("make fixture script executable");
}

fn read_pid_file(path: &Path) -> Option<u32> {
    let text = fs::read_to_string(path).ok()?;
    text.trim().parse::<u32>().ok().filter(|pid| *pid != 0)
}

fn process_alive(pid: u32) -> bool {
    let rc = unsafe { libc::kill(pid as i32, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

async fn wait_for_backend_pid(path: &Path) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(pid) = read_pid_file(path) {
            return pid;
        }
        assert!(Instant::now() < deadline, "backend did not record its pid");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_until_backend_dead(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while process_alive(pid) {
        assert!(
            Instant::now() < deadline,
            "backend pid {pid} stayed alive past deadline"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn rpc<T: DeserializeOwned>(client: &mut Client, method: Method) -> Result<T, ProtocolError> {
    let name = method.name();
    let response = tokio::time::timeout(Duration::from_secs(20), call(client, method))
        .await
        .expect("timed out waiting for RPC response");
    response?.decode::<T>(name)
}

async fn wait_for_session_state(client: &mut Client, generation: u64, target: ProcessState) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            panic!("timed out waiting for generation {generation} to reach {target:?}");
        };
        let event = tokio::time::timeout(remaining, read_event(client))
            .await
            .expect("timed out waiting for session event")
            .expect("read event");
        if let Event::SessionState {
            generation: event_generation,
            state,
            ..
        } = event
            && event_generation == generation
            && state == target
        {
            return;
        }
    }
}

struct LogEvidence {
    batches: u64,
    lines: u64,
    dropped: u64,
    notices: u64,
    max_batch: usize,
    max_notices: usize,
}

async fn drain_logs(client: &mut Client) -> LogEvidence {
    let overall = Instant::now() + Duration::from_secs(15);
    let mut evidence = LogEvidence {
        batches: 0,
        lines: 0,
        dropped: 0,
        notices: 0,
        max_batch: 0,
        max_notices: 0,
    };
    loop {
        let now = Instant::now();
        if now >= overall {
            break;
        }
        let idle = Duration::from_millis(500).min(overall.saturating_duration_since(now));
        match tokio::time::timeout(idle, read_log(client)).await {
            Ok(Ok(batch)) => {
                evidence.batches += 1;
                let mut backend_lines = 0usize;
                let mut batch_notices = 0usize;
                for line in &batch.lines {
                    if line.starts_with("notice:") && line.contains("dropped") {
                        batch_notices += 1;
                    } else {
                        backend_lines += 1;
                    }
                }
                evidence.max_batch = evidence.max_batch.max(backend_lines);
                evidence.max_notices = evidence.max_notices.max(batch_notices);
                evidence.lines += backend_lines as u64;
                evidence.notices += batch_notices as u64;
                evidence.dropped += batch.dropped;
            }
            Ok(Err(error)) => panic!("log stream failed while draining: {error}"),
            Err(_) => break,
        }
    }
    evidence
}

fn assert_path_gone(path: &Path) {
    assert!(
        fs::symlink_metadata(path).is_err(),
        "expected {} to be removed",
        path.display()
    );
}

fn assert_no_helper_calls(fixture: &Fixture) {
    match fs::read_to_string(&fixture.helper_log) {
        Ok(text) => assert!(text.is_empty(), "helper was invoked: {text}"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => panic!("read helper log: {error}"),
    }
}

fn remote_error(error: ProtocolError) -> v2ray_rs_protocol::ErrorBody {
    match error {
        ProtocolError::Remote(body) => body,
        other => panic!("expected remote protocol error, got {other:?}"),
    }
}

#[tokio::test]
async fn daemon_readiness_session_lifecycle_and_shutdown_drain() {
    let mut fixture = Fixture::new(false);
    fixture.start_daemon(0);
    fixture.expect_notify("READY=1").await;
    assert_eq!(
        read_pid_file(&fixture.pid_file),
        Some(fixture.daemon_pid()),
        "pid file records daemon pid after bind"
    );
    assert!(
        fixture.socket.exists(),
        "listener socket exists after READY"
    );

    let (mut first, hello_response) = fixture.connect_client().await;
    assert_eq!(hello_response.protocol_version, PROTOCOL_VERSION);
    let expected = ExpectedIdentity::from_paths(&fixture.paths);
    verify_identity(&hello_response, &expected).expect("daemon identity matches workspace");
    let wrong_profile = ExpectedIdentity {
        profile: "v2ray-rs-other".into(),
        ..expected.clone()
    };
    let mismatch = verify_identity(&hello_response, &wrong_profile)
        .expect_err("identity verification rejects another profile");
    assert!(matches!(mismatch, ProtocolError::IdentityMismatch(_)));
    let wrong_dirs = ExpectedIdentity {
        directories: None,
        ..expected
    };
    assert!(
        verify_identity(&hello_response, &wrong_dirs).is_err(),
        "identity verification rejects missing directory expectation"
    );

    let subscribed: SubscribeResult = rpc(
        &mut first,
        Method::Subscribe {
            events: true,
            logs: false,
        },
    )
    .await
    .expect("subscribe events");
    assert!(subscribed.events);
    assert!(!subscribed.logs);

    let connected: SessionStatus = rpc(&mut first, Method::Connect { target: None })
        .await
        .expect("connect");
    assert_eq!(connected.generation, 1);
    assert_eq!(connected.state, ProcessState::Starting);
    wait_for_session_state(&mut first, 1, ProcessState::Running).await;
    let first_backend_pid = wait_for_backend_pid(&fixture.backend_pid_file).await;
    assert!(
        process_alive(first_backend_pid),
        "backend is running after connect reaches Running"
    );

    drop(first);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        process_alive(first_backend_pid),
        "backend survives client departure"
    );

    let (mut observer, _) = fixture.connect_client().await;
    let _: SubscribeResult = rpc(
        &mut observer,
        Method::Subscribe {
            events: true,
            logs: false,
        },
    )
    .await
    .expect("observer subscribe");
    let status: DaemonStatus = rpc(&mut observer, Method::DaemonStatus)
        .await
        .expect("daemon status");
    assert_eq!(status.pid, fixture.daemon_pid());
    assert_eq!(status.session.generation, 1);
    assert_eq!(status.session.state, ProcessState::Running);
    assert_eq!(status.recovery, RecoveryState::Clean);
    assert!(process_alive(first_backend_pid));

    let disconnected: SessionStatus = rpc(&mut observer, Method::Disconnect)
        .await
        .expect("disconnect");
    assert_eq!(disconnected.generation, 1);
    assert_eq!(disconnected.state, ProcessState::Stopped);
    wait_for_session_state(&mut observer, 1, ProcessState::Stopped).await;
    wait_until_backend_dead(first_backend_pid).await;
    fs::remove_file(&fixture.backend_pid_file).expect("clear fixture backend pid record");

    let reconnected: SessionStatus = rpc(&mut observer, Method::Connect { target: None })
        .await
        .expect("reconnect");
    assert_eq!(reconnected.generation, 2);
    assert_eq!(reconnected.state, ProcessState::Starting);
    wait_for_session_state(&mut observer, 2, ProcessState::Running).await;
    let active_backend_pid = wait_for_backend_pid(&fixture.backend_pid_file).await;
    assert!(process_alive(active_backend_pid));

    let preset = Preset::from_rules("drain-preset", "accepted before SIGTERM", &[]);
    let saved: v2ray_rs_protocol::MutationResult =
        rpc(&mut observer, Method::PresetSave { preset })
            .await
            .expect("preset save");
    assert!(saved.revision > 0);

    fixture.signal_daemon(libc::SIGTERM);
    fixture.expect_notify("STOPPING=1").await;
    let exit = fixture.wait_exit(Duration::from_secs(15)).await;
    assert_eq!(
        exit.code(),
        Some(0),
        "clean SIGTERM shutdown exits 0\n{}",
        fixture.output()
    );
    assert_path_gone(&fixture.socket);
    assert_path_gone(&fixture.pid_file);
    wait_until_backend_dead(active_backend_pid).await;

    let persisted = fs::read_dir(fixture.paths.presets_dir())
        .expect("read presets dir")
        .filter_map(Result::ok)
        .any(|entry| {
            fs::read_to_string(entry.path()).is_ok_and(|text| text.contains("drain-preset"))
        });
    assert!(
        persisted,
        "accepted preset write was drained before shutdown"
    );
}

#[tokio::test]
async fn daemon_reports_bind_failure_without_ready_or_pid_file() {
    let mut fixture = Fixture::new(false);
    let foreign_listener =
        UnixListener::bind(&fixture.socket).expect("bind foreign listener at daemon socket");

    fixture.start_daemon(0);
    let exit = fixture.wait_exit(Duration::from_secs(15)).await;
    assert_eq!(
        exit.code(),
        Some(1),
        "bind failure exits 1\n{}",
        fixture.output()
    );
    let output = fixture.output();
    assert!(
        output.contains("v2ray-rsd: daemon socket"),
        "missing bind-failure diagnostic\n{output}"
    );
    assert!(
        output.contains("is already in use"),
        "missing bind-failure reason\n{output}"
    );

    let mut buf = [0u8; 128];
    match tokio::time::timeout(Duration::from_millis(300), fixture.notify.recv(&mut buf)).await {
        Ok(Ok(n)) => panic!(
            "unexpected notify datagram after bind failure: {}",
            String::from_utf8_lossy(&buf[..n])
        ),
        Ok(Err(err)) => panic!("notify recv failed: {err}"),
        Err(_) => {}
    }

    assert_eq!(read_pid_file(&fixture.pid_file), None);
    assert!(
        !fixture.pid_file.exists(),
        "bind failure must not leave a PID file"
    );

    assert!(
        fixture.socket.exists(),
        "foreign listener socket survives daemon startup"
    );
    let _stream =
        UnixStream::connect(&fixture.socket).expect("connect to surviving foreign listener");
    let (_accepted, _) = foreign_listener
        .accept()
        .expect("foreign listener accepts connection");
}

#[tokio::test]
async fn backend_log_burst_drops_are_bounded_while_control_transitions_arrive() {
    let mut fixture = Fixture::new(false);
    fixture.start_daemon(BURST_LINES);
    fixture.expect_notify("READY=1").await;

    let (mut client, _) = fixture.connect_client().await;
    let subscribed: SubscribeResult = rpc(
        &mut client,
        Method::Subscribe {
            events: true,
            logs: true,
        },
    )
    .await
    .expect("subscribe events and logs");
    assert!(subscribed.events);
    assert!(subscribed.logs);

    let connected: SessionStatus = rpc(&mut client, Method::Connect { target: None })
        .await
        .expect("connect");
    assert_eq!(connected.generation, 1);

    tokio::time::sleep(Duration::from_millis(500)).await;
    wait_for_session_state(&mut client, 1, ProcessState::Starting).await;
    wait_for_session_state(&mut client, 1, ProcessState::Running).await;

    let evidence = drain_logs(&mut client).await;
    assert!(evidence.batches > 0, "no log batches observed");
    assert!(evidence.lines > 0, "no backend log lines observed");
    assert!(
        evidence.max_batch <= 512,
        "batch exceeded bounded backend line count: {}",
        evidence.max_batch
    );
    assert!(
        evidence.max_notices <= 1,
        "batch carried more than one upstream notice: {}",
        evidence.max_notices
    );
    assert!(
        evidence.lines < u64::from(BURST_LINES),
        "expected loss on armed stream, observed {} lines for burst {BURST_LINES}",
        evidence.lines
    );
    let drop_reported = evidence.dropped > 0 || evidence.notices > 0;
    assert!(
        drop_reported,
        "expected drop evidence, batches={} lines={} dropped={} notices={} max_batch={} max_notices={}",
        evidence.batches,
        evidence.lines,
        evidence.dropped,
        evidence.notices,
        evidence.max_batch,
        evidence.max_notices
    );

    let disconnected: SessionStatus = rpc(&mut client, Method::Disconnect)
        .await
        .expect("disconnect");
    assert_eq!(disconnected.state, ProcessState::Stopped);
    wait_for_session_state(&mut client, 1, ProcessState::Stopped).await;

    fixture.signal_daemon(libc::SIGTERM);
    fixture.expect_notify("STOPPING=1").await;
    let exit = fixture.wait_exit(Duration::from_secs(15)).await;
    assert_eq!(
        exit.code(),
        Some(0),
        "SIGTERM after log burst exits 0\n{}",
        fixture.output()
    );
    assert_path_gone(&fixture.socket);
    assert_path_gone(&fixture.pid_file);
}

#[tokio::test]
async fn malformed_tun_journal_fails_shutdown_and_gates_recovery() {
    let mut fixture = Fixture::new(true);
    fixture.start_daemon(0);
    fixture.expect_notify("READY=1").await;
    assert_eq!(read_pid_file(&fixture.pid_file), Some(fixture.daemon_pid()));
    assert!(fixture.paths.tun_session_path().exists());

    fixture.signal_daemon(libc::SIGTERM);
    fixture.expect_notify("STOPPING=1").await;
    let first_exit = fixture.wait_exit(Duration::from_secs(15)).await;
    assert_eq!(
        first_exit.code(),
        Some(1),
        "failed teardown exits 1\n{}",
        fixture.output()
    );
    assert_path_gone(&fixture.socket);
    assert_path_gone(&fixture.pid_file);
    assert_eq!(
        fs::read(fixture.paths.tun_session_path()).expect("TUN journal remains"),
        MALFORMED_TUN_JOURNAL,
        "failed teardown keeps the TUN journal untouched"
    );
    assert_no_helper_calls(&fixture);

    fixture.start_daemon(0);
    fixture.expect_notify("READY=1").await;

    let (mut client, _) = fixture.connect_client().await;
    let recovery: RecoveryState = rpc(&mut client, Method::RecoveryStatus)
        .await
        .expect("recovery status");
    let RecoveryState::Pending {
        kind,
        detail,
        operator_action,
    } = &recovery
    else {
        panic!("expected pending recovery, got {recovery:?}");
    };
    assert_eq!(kind, &RecoveryKind::Tun);
    assert!(
        detail.contains("TUN recovery failed"),
        "unexpected recovery detail: {detail}"
    );
    assert!(
        operator_action.contains("v2ray-rs-netctl"),
        "unexpected operator action: {operator_action}"
    );

    let connect_error = rpc::<SessionStatus>(&mut client, Method::Connect { target: None })
        .await
        .expect_err("connect refused while recovery pending");
    let connect_body = remote_error(connect_error);
    assert_eq!(connect_body.code, ErrorCode::RecoveryPending);
    let reported: RecoveryState =
        serde_json::from_value(connect_body.details).expect("recovery_pending details");
    assert_eq!(reported, recovery);
    assert!(
        !fixture.backend_pid_file.exists(),
        "gated connect must not start the backend"
    );

    let recover_error = rpc::<RecoveryState>(
        &mut client,
        Method::Recover {
            iface: "tun99".into(),
            backend: BackendType::SingBox,
        },
    )
    .await
    .expect_err("mismatched recovery target must be rejected");
    let recover_body = remote_error(recover_error);
    assert_eq!(recover_body.code, ErrorCode::ValidationFailed);
    assert!(
        recover_body.message.contains("does not match"),
        "unexpected recover error: {}",
        recover_body.message
    );
    assert_no_helper_calls(&fixture);
    assert_eq!(
        fs::read(fixture.paths.tun_session_path())
            .expect("TUN journal remains after rejected recover"),
        MALFORMED_TUN_JOURNAL
    );

    fixture.signal_daemon(libc::SIGTERM);
    fixture.expect_notify("STOPPING=1").await;
    let second_exit = fixture.wait_exit(Duration::from_secs(15)).await;
    assert_eq!(
        second_exit.code(),
        Some(1),
        "pending recovery teardown exits 1\n{}",
        fixture.output()
    );
    assert_path_gone(&fixture.socket);
    assert_path_gone(&fixture.pid_file);
    assert_eq!(
        fs::read(fixture.paths.tun_session_path())
            .expect("TUN journal remains after second shutdown"),
        MALFORMED_TUN_JOURNAL
    );
    assert_no_helper_calls(&fixture);
}

fn isolated_guest_child() -> bool {
    std::env::var(ISOLATED_GUEST_ENV).as_deref() == Ok("1")
}

fn namespaced_guest_child() -> bool {
    isolated_guest_child() && std::env::var_os(ISOLATED_HOST_NETNS_ENV).is_some()
}

fn prerequisite_missing(message: &str) -> ! {
    panic!("missing prerequisite: {message}");
}

fn run_bounded(mut command: Command, label: &str, timeout: Duration) -> std::process::Output {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .unwrap_or_else(|error| prerequisite_missing(&format!("{label} could not spawn: {error}")));
    let deadline = Instant::now() + timeout;
    loop {
        match child
            .try_wait()
            .unwrap_or_else(|error| panic!("{label} wait failed: {error}"))
        {
            Some(_) => {
                return child
                    .wait_with_output()
                    .unwrap_or_else(|error| panic!("{label} output collection failed: {error}"));
            }
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("{label} exceeded {timeout:?}");
            }
            None => std::thread::sleep(Duration::from_millis(25)),
        }
    }
}

fn require_root_executable(path: &str, label: &str) {
    let resolved = fs::canonicalize(path).unwrap_or_else(|error| {
        prerequisite_missing(&format!("{label} {path} is unavailable: {error}"))
    });
    let meta = fs::metadata(&resolved).unwrap_or_else(|error| {
        prerequisite_missing(&format!("{label} {path} metadata unavailable: {error}"))
    });
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o111 == 0 {
        prerequisite_missing(&format!(
            "{label} {path} is not a root-owned executable regular file"
        ));
    }
}

fn check_managed_netctl() {
    let path = Path::new(MANAGED_NETCTL);
    let meta = fs::symlink_metadata(path).unwrap_or_else(|error| {
        prerequisite_missing(&format!(
            "managed helper {MANAGED_NETCTL} is unavailable: {error}"
        ))
    });
    if meta.file_type().is_symlink()
        || !meta.is_file()
        || meta.uid() != 0
        || meta.mode() & 0o022 != 0
        || meta.mode() & 0o111 == 0
    {
        prerequisite_missing(&format!(
            "managed helper {MANAGED_NETCTL} is not a root-owned non-symlink executable regular file without non-root write bits"
        ));
    }
    for parent in path.ancestors().skip(1) {
        if parent.as_os_str().is_empty() {
            break;
        }
        let parent_meta = fs::symlink_metadata(parent).unwrap_or_else(|error| {
            prerequisite_missing(&format!(
                "managed helper parent {} metadata unavailable: {error}",
                parent.display()
            ))
        });
        if parent_meta.file_type().is_symlink()
            || !parent_meta.is_dir()
            || parent_meta.uid() != 0
            || parent_meta.mode() & 0o022 != 0
        {
            prerequisite_missing(&format!(
                "managed helper parent {} is not a protected root-owned directory",
                parent.display()
            ));
        }
    }
}

fn absolute_path_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| {
            candidate
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0)
        })
}

fn check_pkexec_resolution() {
    let expected = fs::canonicalize(REAL_PKEXEC).unwrap_or_else(|error| {
        prerequisite_missing(&format!(
            "real pkexec {REAL_PKEXEC} is unresolvable: {error}"
        ))
    });
    let resolved = absolute_path_program("pkexec")
        .unwrap_or_else(|| prerequisite_missing("real pkexec is not on an absolute PATH entry"));
    let canonical = fs::canonicalize(&resolved).unwrap_or_else(|error| {
        prerequisite_missing(&format!(
            "resolved pkexec {} is unresolvable: {error}",
            resolved.display()
        ))
    });
    if canonical != expected {
        prerequisite_missing(&format!(
            "PATH resolves pkexec to {}, not real {REAL_PKEXEC}",
            canonical.display()
        ));
    }
}

fn check_guest_prerequisites() {
    if unsafe { libc::geteuid() } != 0 {
        prerequisite_missing("guest root (effective uid 0) is required");
    }
    require_root_executable(REAL_IP, "real ip");
    require_root_executable(REAL_PKEXEC, "real pkexec");
    check_pkexec_resolution();
    check_managed_netctl();
}

fn check_parent_prerequisites() {
    check_guest_prerequisites();
    require_root_executable(REAL_UNSHARE, "real unshare");
}

fn network_namespace_inode() -> u64 {
    fs::metadata("/proc/self/ns/net")
        .unwrap_or_else(|error| {
            prerequisite_missing(&format!("/proc/self/ns/net is unavailable: {error}"))
        })
        .ino()
}

fn ip(args: &[&str]) -> String {
    let label = format!("ip {}", args.join(" "));
    let mut command = Command::new(REAL_IP);
    command.args(args);
    let output = run_bounded(command, &label, GUEST_COMMAND_TIMEOUT);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{label} failed: {stderr}");
    stdout
}

fn singbox_rule_witness_present() -> bool {
    let table = SINGBOX_ROUTE_TABLE.to_string();
    let prefix = format!("{WITNESS_RULE_PREF}:");
    let lookup = format!("lookup {table}");
    ip(&["-4", "rule", "show"])
        .lines()
        .any(|line| line.trim_start().starts_with(&prefix) && line.contains(&lookup))
}

fn singbox_route_witness_present() -> bool {
    let table = SINGBOX_ROUTE_TABLE.to_string();
    ip(&["-4", "route", "show", "table", "all"])
        .lines()
        .any(|line| {
            let mut tokens = line.split_whitespace();
            tokens.next() == Some(WITNESS_ROUTE)
                && tokens
                    .collect::<Vec<_>>()
                    .windows(2)
                    .any(|pair| pair == ["table", table.as_str()])
        })
}

fn install_singbox_witness() {
    let table = SINGBOX_ROUTE_TABLE.to_string();
    let pref = WITNESS_RULE_PREF.to_string();
    ip(&["-4", "rule", "add", "pref", &pref, "lookup", &table]);
    ip(&[
        "-4",
        "route",
        "add",
        WITNESS_ROUTE,
        "dev",
        "lo",
        "table",
        &table,
    ]);
}

fn run_namespaced_guest_recovery() {
    assert!(
        !namespaced_guest_child(),
        "namespace child must never recurse into namespace re-exec"
    );
    check_parent_prerequisites();
    let host_inode = network_namespace_inode();
    let exe = std::env::current_exe().unwrap_or_else(|error| {
        prerequisite_missing(&format!("current test binary is unavailable: {error}"))
    });
    // real guest polkitd treats a nested PID namespace as a replaced peer and
    // rejects pkexec, so share the guest PID and user namespaces with PolicyKit
    // and isolate only the network namespace. The disposable VM stays the
    // descendant cleanup boundary.
    let mut command = Command::new(REAL_UNSHARE);
    command
        .arg("--net")
        .arg("--")
        .arg(&exe)
        .arg("--ignored")
        .arg("--exact")
        .arg(GUEST_TEST_NAME)
        .arg("--nocapture")
        .arg("--test-threads=1")
        .env(ISOLATED_GUEST_ENV, "1")
        .env(ISOLATED_HOST_NETNS_ENV, host_inode.to_string());
    let output = run_bounded(
        command,
        "isolated guest recovery namespace child",
        GUEST_CHILD_TIMEOUT,
    );
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        output.status.success(),
        "isolated guest child failed\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}"
    );
    assert!(
        stdout.contains("EVIDENCE guest_real_recovery=clean"),
        "isolated guest child did not run the recovery scenario\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}"
    );
    println!(
        "== guest_real_recovery_clears_failed_shutdown_gate: namespace child output ==\n{stdout}"
    );
}

async fn run_guest_recovery_scenario() {
    if !isolated_guest_child() {
        prerequisite_missing(&format!("{ISOLATED_GUEST_ENV}=1 is required"));
    }
    check_guest_prerequisites();
    let host_inode = std::env::var(ISOLATED_HOST_NETNS_ENV)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_else(|| {
            prerequisite_missing(&format!(
                "{ISOLATED_HOST_NETNS_ENV} must carry the parent network namespace inode"
            ))
        });
    let current_inode = network_namespace_inode();
    if current_inode == host_inode {
        prerequisite_missing(
            "isolated guest child is not in a fresh network namespace before route mutation",
        );
    }
    ip(&["link", "set", "lo", "up"]);

    let mut fixture = Fixture::new(false);
    fixture.start_daemon(0);
    fixture.expect_notify("READY=1").await;

    let (mut client, _) = fixture.connect_client().await;
    let subscribed: SubscribeResult = rpc(
        &mut client,
        Method::Subscribe {
            events: true,
            logs: false,
        },
    )
    .await
    .expect("subscribe events");
    assert!(subscribed.events);

    let connected: SessionStatus = rpc(&mut client, Method::Connect { target: None })
        .await
        .expect("connect");
    assert_eq!(connected.generation, 1);
    wait_for_session_state(&mut client, 1, ProcessState::Running).await;
    let backend_pid = wait_for_backend_pid(&fixture.backend_pid_file).await;
    assert!(
        process_alive(backend_pid),
        "fake backend is running after Running"
    );

    assert!(!singbox_rule_witness_present());
    assert!(!singbox_route_witness_present());
    install_singbox_witness();
    assert!(singbox_rule_witness_present());
    assert!(singbox_route_witness_present());

    fs::write(fixture.paths.tun_session_path(), MALFORMED_TUN_JOURNAL)
        .expect("inject malformed TUN journal during active session");

    fixture.signal_daemon(libc::SIGTERM);
    fixture.expect_notify("STOPPING=1").await;
    let failed_exit = fixture.wait_exit(Duration::from_secs(15)).await;
    assert_eq!(
        failed_exit.code(),
        Some(1),
        "failed teardown exits 1\n{}",
        fixture.output()
    );
    assert_path_gone(&fixture.socket);
    assert_path_gone(&fixture.pid_file);
    wait_until_backend_dead(backend_pid).await;
    assert_eq!(
        fs::read(fixture.paths.tun_session_path()).expect("injected TUN journal remains"),
        MALFORMED_TUN_JOURNAL,
        "failed teardown keeps the injected TUN journal untouched"
    );
    assert!(
        singbox_rule_witness_present(),
        "failed teardown keeps the table 2022 rule witness"
    );
    assert!(
        singbox_route_witness_present(),
        "failed teardown keeps the table 2022 route witness"
    );
    assert_no_helper_calls(&fixture);
    drop(client);
    fs::remove_file(&fixture.backend_pid_file).expect("clear stale backend pid record");

    fixture.start_daemon(0);
    fixture.expect_notify("READY=1").await;

    let (mut client, _) = fixture.connect_client().await;
    let _: SubscribeResult = rpc(
        &mut client,
        Method::Subscribe {
            events: true,
            logs: false,
        },
    )
    .await
    .expect("subscribe events after restart");
    let recovery: RecoveryState = rpc(&mut client, Method::RecoveryStatus)
        .await
        .expect("recovery status after restart");
    let RecoveryState::Pending {
        kind,
        detail,
        operator_action,
    } = &recovery
    else {
        panic!("expected pending recovery after restart, got {recovery:?}");
    };
    assert_eq!(kind, &RecoveryKind::Tun);
    assert!(
        detail.contains("TUN recovery failed"),
        "unexpected recovery detail: {detail}"
    );
    assert!(
        operator_action.contains("v2ray-rs-netctl")
            && operator_action.contains("--iface tun0")
            && operator_action.contains("--singbox"),
        "unexpected operator action: {operator_action}"
    );

    let connect_error = rpc::<SessionStatus>(&mut client, Method::Connect { target: None })
        .await
        .expect_err("connect refused while recovery pending");
    assert_eq!(remote_error(connect_error).code, ErrorCode::RecoveryPending);
    assert!(
        !fixture.backend_pid_file.exists(),
        "gated connect must not start the backend"
    );

    let privileges: PrivilegesReport = rpc(&mut client, Method::ProbePrivileges)
        .await
        .expect("probe privileges");
    assert_eq!(
        privileges.helper_path,
        PathBuf::from(MANAGED_NETCTL),
        "helper resolution must select the installed managed netctl, not fixture PATH stubs"
    );

    let recovered: RecoveryState = rpc(
        &mut client,
        Method::Recover {
            iface: "tun0".into(),
            backend: BackendType::SingBox,
        },
    )
    .await
    .expect("real operator recovery");
    assert_eq!(recovered, RecoveryState::Clean);
    assert_path_gone(&fixture.paths.tun_session_path());
    assert!(
        !singbox_rule_witness_present(),
        "recovery must remove the table 2022 rule witness"
    );
    assert!(
        !singbox_route_witness_present(),
        "recovery must remove the table 2022 route witness"
    );
    assert_no_helper_calls(&fixture);

    let connected: SessionStatus = rpc(&mut client, Method::Connect { target: None })
        .await
        .expect("connect after recovery");
    assert_eq!(connected.generation, 1);
    wait_for_session_state(&mut client, 1, ProcessState::Running).await;
    let second_backend_pid = wait_for_backend_pid(&fixture.backend_pid_file).await;
    assert!(process_alive(second_backend_pid));

    fixture.signal_daemon(libc::SIGTERM);
    fixture.expect_notify("STOPPING=1").await;
    let exit = fixture.wait_exit(Duration::from_secs(15)).await;
    assert_eq!(
        exit.code(),
        Some(0),
        "orderly shutdown exits 0\n{}",
        fixture.output()
    );
    assert_path_gone(&fixture.socket);
    assert_path_gone(&fixture.pid_file);
    wait_until_backend_dead(second_backend_pid).await;
    assert!(!singbox_rule_witness_present());
    assert!(!singbox_route_witness_present());
    assert_no_helper_calls(&fixture);
    println!("EVIDENCE guest_real_recovery=clean");
}

#[tokio::test]
#[ignore = "requires guest root with V2RAY_RS_ISOLATED_GUEST=1, real ip/pkexec, and trusted managed netctl"]
async fn guest_real_recovery_clears_failed_shutdown_gate() {
    if !isolated_guest_child() {
        prerequisite_missing(&format!("{ISOLATED_GUEST_ENV}=1 is required"));
    }
    if namespaced_guest_child() {
        run_guest_recovery_scenario().await;
    } else {
        run_namespaced_guest_recovery();
    }
}
