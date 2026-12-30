use std::fs::{self, File};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::Arc;
use std::time::Duration;

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use tempfile::TempDir;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio::time::timeout;
use uuid::Uuid;
use v2ray_rs_core::instance::{
    CURRENT_SCHEMA_VERSION, CompatibilityResult, InstanceError, InstanceLock, InstanceStamp,
    check_compatibility,
};
use v2ray_rs_core::models::{
    AppSettings, BackendConfig, BackendType, ConnectionMetadata, ConnectionNodeRef,
    HealthCheckSettings, Language, ManualNode, ProxyNode, RealDelaySettings, RoutingRule,
    RoutingRuleSet, RuleAction, RuleMatch, SubscriptionNode, SubscriptionSource, TransportSettings,
    TunConfig, VlessConfig,
};
use v2ray_rs_core::persistence::{AppPaths, PersistenceError, save_manual_nodes, save_settings};
use v2ray_rs_core::profile::AppProfile;
use v2ray_rs_protocol::{Event, ProcessState};
use v2ray_rs_ui::{BridgeEvent, BridgePhase, DaemonBridge, DaemonTarget, ServiceRunner};

const TIMEOUT: Duration = Duration::from_secs(20);
const RETRY_TIMEOUT: Duration = Duration::from_secs(60);
const CLI_TIMEOUT: Duration = Duration::from_secs(20);
const FIXTURE_NODE_UUID: &str = "11111111-1111-4111-8111-111111111111";

const FAKE_BACKEND: &str = r#"#!/bin/sh
case "${1:-}" in
  version)
    printf 'Xray 26.6.27\n'
    exit 0
    ;;
  check)
    exit 0
    ;;
  run)
    if [ "${2:-}" = "-test" ]; then
      exit 0
    fi
    if [ -n "${FAKE_BACKEND_PID_FILE:-}" ]; then
      printf '%s\n' "$$" > "$FAKE_BACKEND_PID_FILE"
    fi
    trap 'exit 0' TERM INT
    while :; do
      sleep 0.05
    done
    ;;
esac
exit 1
"#;

fn sample_vless(name: &str, address: &str, port: u16) -> ProxyNode {
    ProxyNode::Vless(VlessConfig {
        address: address.to_string(),
        port,
        uuid: Uuid::new_v4().to_string(),
        flow: None,
        encryption: Some("none".to_string()),
        transport: TransportSettings::Tcp,
        tls: None,
        remark: Some(name.to_string()),
    })
}

fn write_script(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create fixture script dir");
    }
    fs::write(path, body).expect("write fixture script");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .expect("make fixture script executable");
}

fn daemon_binary_source() -> PathBuf {
    let path = match std::env::var_os("V2RAY_RSD_PATH") {
        Some(path) => PathBuf::from(path),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/v2ray-rsd"),
    };
    assert!(
        path.is_file(),
        "daemon binary missing at {}; run cargo build -p v2ray-rs-daemon",
        path.display()
    );
    path
}

fn ctl_binary_source() -> PathBuf {
    let path = match std::env::var_os("V2RAY_RSCTL_PATH") {
        Some(path) => PathBuf::from(path),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/v2ray-rsctl"),
    };
    assert!(
        path.is_file(),
        "CLI binary missing at {}; run cargo build -p v2ray-rs-cli",
        path.display()
    );
    path
}

struct DirFixture {
    _tmp: TempDir,
    root: PathBuf,
    paths: AppPaths,
    socket: PathBuf,
    pid_file: PathBuf,
}

impl DirFixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().to_path_buf();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("private temp root");
        let paths = AppPaths::for_profile_in(AppProfile::Test, &root);
        paths.ensure_dirs().expect("workspace dirs");
        let socket = paths.daemon_socket_path().to_path_buf();
        let pid_file = root.join("v2ray-rsd.pid");
        Self {
            _tmp: tmp,
            root,
            paths,
            socket,
            pid_file,
        }
    }

    fn ctl_command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(ctl_binary_source());
        command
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
            .arg("--json");
        for arg in args {
            command.arg(arg);
        }
        command
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .env_remove("V2RAY_RS_CONFIG_DIR")
            .env_remove("V2RAY_RS_DATA_DIR")
            .env_remove("V2RAY_RS_CACHE_DIR")
            .env_remove("V2RAY_RS_RUNTIME_DIR")
            .env_remove("V2RAY_RS_STATE_DIR")
            .env_remove("V2RAY_RS_SOCKET")
            .env_remove("V2RAY_RS_PROFILE")
            .env_remove("V2RAY_RS_PEER_GROUP")
            .env_remove("V2RAYRS_ANTIDPI_STATE");
        command
    }

    async fn ctl_json(&self, args: &[&str]) -> Output {
        let mut command = self.ctl_command(args);
        match timeout(CLI_TIMEOUT, command.output()).await {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => panic!("run v2ray-rsctl {args:?}: {err}"),
            Err(_) => panic!("v2ray-rsctl {args:?} timed out after {CLI_TIMEOUT:?}"),
        }
    }
}

struct Harness {
    dirs: DirFixture,
    notify: UnixDatagram,
    child: Child,
    reaped: bool,
    backend_pid_file: PathBuf,
    _socks_listener: TcpListener,
}

impl Harness {
    async fn start() -> Self {
        let dirs = DirFixture::new();
        let root = dirs.root.clone();
        let backend_pid_file = root.join("backend.pid");
        let fake_backend = root.join("bin/fake-xray");
        write_script(&fake_backend, FAKE_BACKEND);

        let socks_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind fixture socks port");
        let socks_port = socks_listener
            .local_addr()
            .expect("fixture socks addr")
            .port();
        let settings = AppSettings {
            backend: BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(fake_backend),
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
        save_settings(&dirs.paths, &settings).expect("save fixture settings");

        let node = ProxyNode::Vless(VlessConfig {
            address: "127.0.0.1".into(),
            port: 443,
            uuid: FIXTURE_NODE_UUID.into(),
            encryption: None,
            flow: None,
            transport: TransportSettings::Tcp,
            tls: None,
            remark: Some("fixture-node".into()),
        });
        save_manual_nodes(&dirs.paths, &[ManualNode::new(node)]).expect("save fixture manual node");
        fs::write(
            root.join("subscription.txt"),
            "vless://11111111-1111-4111-8111-111111111111@127.0.0.1:443#alpha\n",
        )
        .expect("write fixture subscription file");

        let notify = UnixDatagram::bind(root.join("notify.sock")).expect("bind notify socket");
        notify.set_nonblocking(true).expect("nonblocking notify");
        let child = Self::spawn_daemon(&dirs, &backend_pid_file);
        let mut harness = Self {
            dirs,
            notify,
            child,
            reaped: false,
            backend_pid_file,
            _socks_listener: socks_listener,
        };
        harness.wait_ready().await;
        harness
    }

    fn spawn_daemon(dirs: &DirFixture, backend_pid_file: &Path) -> Child {
        let stderr_log =
            File::create(dirs.root.join("daemon.stderr")).expect("create daemon stderr log");
        let mut command = Command::new(daemon_binary_source());
        command
            .arg("--profile")
            .arg("test")
            .arg("--config-dir")
            .arg(dirs.paths.config_dir())
            .arg("--data-dir")
            .arg(dirs.paths.data_dir())
            .arg("--cache-dir")
            .arg(dirs.paths.cache_dir())
            .arg("--runtime-dir")
            .arg(dirs.paths.runtime_dir())
            .arg("--state-dir")
            .arg(dirs.paths.state_dir())
            .arg("--socket")
            .arg(&dirs.socket)
            .arg("--pid-file")
            .arg(&dirs.pid_file)
            .arg("--log-level")
            .arg("info")
            .env("NOTIFY_SOCKET", dirs.root.join("notify.sock"))
            .env("HOME", &dirs.root)
            .env("XDG_CONFIG_HOME", dirs.root.join("xdg-config"))
            .env("XDG_DATA_HOME", dirs.root.join("xdg-data"))
            .env("XDG_CACHE_HOME", dirs.root.join("xdg-cache"))
            .env("XDG_STATE_HOME", dirs.root.join("xdg-state"))
            .env("XDG_RUNTIME_DIR", dirs.root.join("xdg-runtime"))
            .env("FAKE_BACKEND_PID_FILE", backend_pid_file)
            .env_remove("V2RAY_RS_CONFIG_DIR")
            .env_remove("V2RAY_RS_DATA_DIR")
            .env_remove("V2RAY_RS_CACHE_DIR")
            .env_remove("V2RAY_RS_RUNTIME_DIR")
            .env_remove("V2RAY_RS_STATE_DIR")
            .env_remove("V2RAY_RS_SOCKET")
            .env_remove("V2RAY_RS_PROFILE")
            .env_remove("V2RAY_RS_PEER_GROUP")
            .env_remove("V2RAYRS_ANTIDPI_STATE")
            .env_remove("RUST_LOG")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr_log))
            .process_group(0)
            .kill_on_drop(true);
        command.spawn().expect("spawn v2ray-rsd")
    }

    fn pid(&self) -> u32 {
        self.child.id().expect("daemon pid")
    }

    fn diagnostics(&self) -> String {
        let stderr = fs::read_to_string(self.dirs.root.join("daemon.stderr")).unwrap_or_default();
        let log = fs::read_to_string(self.dirs.paths.logs_dir().join("v2ray-rsd.log"))
            .unwrap_or_default();
        format!("stderr={stderr:?} log={log:?}")
    }

    async fn wait_ready(&mut self) {
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        let mut buf = [0u8; 64];
        loop {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.reaped = true;
                panic!(
                    "daemon exited before READY with {status}\n{}",
                    self.diagnostics()
                );
            }
            match self.notify.recv(&mut buf) {
                Ok(n) if &buf[..n] == b"READY=1" => return,
                Ok(n) if &buf[..n] == b"STOPPING=1" => {}
                Ok(n) => panic!(
                    "unexpected readiness datagram {:?}\n{}",
                    &buf[..n],
                    self.diagnostics()
                ),
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        tokio::time::Instant::now() < deadline,
                        "timed out waiting for READY=1\n{}",
                        self.diagnostics()
                    );
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(err) => panic!("read readiness datagram: {err}"),
            }
        }
    }

    fn signal(&self, signal: Signal) {
        kill(Pid::from_raw(self.pid() as i32), signal)
            .unwrap_or_else(|err| panic!("signal daemon {}: {err}", self.pid()));
    }

    async fn wait_exit(&mut self, limit: Duration) -> std::process::ExitStatus {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.reaped = true;
                    return status;
                }
                Ok(None) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Ok(None) => panic!(
                    "daemon did not exit within {limit:?}\n{}",
                    self.diagnostics()
                ),
                Err(err) => panic!("poll daemon child: {err}"),
            }
        }
    }

    async fn shutdown(&mut self) {
        assert!(!self.reaped, "daemon already stopped");
        self.signal(Signal::SIGTERM);
        let status = self.wait_exit(TIMEOUT).await;
        assert_eq!(
            status.code(),
            Some(0),
            "daemon SIGTERM exit\n{}",
            self.diagnostics()
        );
        assert!(
            !self.dirs.socket.exists(),
            "socket must be removed on exit: {}",
            self.dirs.socket.display()
        );
        assert!(
            !self.dirs.pid_file.exists(),
            "pid file must be removed on exit: {}",
            self.dirs.pid_file.display()
        );
    }

    async fn restart(&mut self) {
        assert!(self.reaped, "stop the daemon before restarting");
        self.child = Self::spawn_daemon(&self.dirs, &self.backend_pid_file);
        self.reaped = false;
        self.wait_ready().await;
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        if let Some(pid) = self.child.id() {
            let _ = kill(Pid::from_raw(-(pid as i32)), Signal::SIGKILL);
        }
        let _ = self.child.start_kill();
    }
}

struct BridgeSession {
    _lock: InstanceLock,
    _runner: ServiceRunner,
    bridge: Arc<DaemonBridge>,
    events: mpsc::UnboundedReceiver<BridgeEvent>,
}

impl BridgeSession {
    async fn open(paths: &AppPaths, socket: &Path) -> Self {
        let lock = InstanceLock::acquire_ui(paths).expect("acquire UI lock");
        let target = DaemonTarget::for_socket(socket.to_path_buf(), paths);
        let runner = ServiceRunner::default();
        let (bridge, events) = runner.spawn_bridge(tokio::runtime::Handle::current(), target);
        Self {
            _lock: lock,
            _runner: runner,
            bridge,
            events,
        }
    }

    async fn wait_ready(&mut self, context: &str) {
        wait_for_ready(&self.bridge, &mut self.events, context).await;
    }
}

async fn await_receipt<T>(
    receipt: tokio::sync::oneshot::Receiver<Result<T, PersistenceError>>,
    context: &str,
) -> T {
    match timeout(TIMEOUT, receipt).await {
        Ok(Ok(Ok(value))) => value,
        Ok(Ok(Err(err))) => panic!("{context}: {err}"),
        Ok(Err(err)) => panic!("{context}: receipt closed: {err}"),
        Err(_) => panic!("{context}: receipt timed out after {TIMEOUT:?}"),
    }
}

async fn wait_for_ready(
    bridge: &DaemonBridge,
    events: &mut mpsc::UnboundedReceiver<BridgeEvent>,
    context: &str,
) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "{context}: timed out waiting for Ready (phase {:?})",
            bridge.phase()
        );
        let event = timeout(remaining, events.recv())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "{context}: timed out waiting for Ready (phase {:?})",
                    bridge.phase()
                )
            })
            .unwrap_or_else(|| panic!("{context}: bridge event stream closed"));
        match event {
            BridgeEvent::Phase(BridgePhase::Ready) => {
                assert_eq!(
                    bridge.phase(),
                    BridgePhase::Ready,
                    "{context}: phase mismatch"
                );
                assert!(
                    bridge.settings_snapshot().is_ok(),
                    "{context}: bridge reported Ready before the workspace snapshot arrived"
                );
                return;
            }
            BridgeEvent::Phase(BridgePhase::Failed { manual_retry }) => {
                panic!("{context}: bridge failed (manual_retry={manual_retry})");
            }
            _ => {}
        }
    }
}

async fn wait_for_reconnecting(
    bridge: &DaemonBridge,
    events: &mut mpsc::UnboundedReceiver<BridgeEvent>,
    context: &str,
) -> u32 {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "{context}: timed out waiting for Reconnecting (phase {:?})",
            bridge.phase()
        );
        let event = timeout(remaining, events.recv())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "{context}: timed out waiting for Reconnecting (phase {:?})",
                    bridge.phase()
                )
            })
            .unwrap_or_else(|| panic!("{context}: bridge event stream closed"));
        match event {
            BridgeEvent::Phase(BridgePhase::Reconnecting { attempt }) => return attempt,
            BridgeEvent::Phase(BridgePhase::Failed { manual_retry }) => {
                panic!("{context}: bridge failed (manual_retry={manual_retry})");
            }
            _ => {}
        }
    }
}

async fn wait_for_failed(
    bridge: &DaemonBridge,
    events: &mut mpsc::UnboundedReceiver<BridgeEvent>,
    context: &str,
) -> bool {
    let deadline = tokio::time::Instant::now() + RETRY_TIMEOUT;
    let mut expected_attempt = 1u32;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "{context}: timed out waiting for Failed (phase {:?})",
            bridge.phase()
        );
        let event = timeout(remaining, events.recv())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "{context}: timed out waiting for Failed (phase {:?})",
                    bridge.phase()
                )
            })
            .unwrap_or_else(|| panic!("{context}: bridge event stream closed"));
        match event {
            BridgeEvent::Phase(BridgePhase::Reconnecting { attempt }) => {
                assert_eq!(
                    attempt, expected_attempt,
                    "{context}: reconnect attempts must run 1 through 6"
                );
                expected_attempt += 1;
            }
            BridgeEvent::Phase(BridgePhase::Failed { manual_retry }) => {
                assert_eq!(
                    expected_attempt, 7,
                    "{context}: Failed before reconnect attempts 1 through 6 completed"
                );
                return manual_retry;
            }
            BridgeEvent::Phase(BridgePhase::Ready) => {
                panic!("{context}: bridge became Ready instead of failing");
            }
            _ => {}
        }
    }
}

/// Waits for a committed snapshot event newer than `baseline`.
///
/// The bridge installs a snapshot before it queues `BridgeEvent::Snapshot`, so a
/// queued event can be older than the state the predicate reads. The revision
/// guard rejects those stale events.
async fn wait_for_snapshot(
    bridge: &DaemonBridge,
    events: &mut mpsc::UnboundedReceiver<BridgeEvent>,
    baseline: u64,
    predicate: impl Fn(&DaemonBridge) -> bool,
    context: &str,
) -> u64 {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "{context}: timed out waiting for snapshot (phase {:?})",
            bridge.phase()
        );
        let event = timeout(remaining, events.recv())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "{context}: timed out waiting for snapshot (phase {:?})",
                    bridge.phase()
                )
            })
            .unwrap_or_else(|| panic!("{context}: bridge event stream closed"));
        match event {
            BridgeEvent::Snapshot { revision } if revision > baseline && predicate(bridge) => {
                return revision;
            }
            BridgeEvent::Phase(BridgePhase::Failed { manual_retry }) => {
                panic!("{context}: bridge failed (manual_retry={manual_retry})");
            }
            _ => {}
        }
    }
}

async fn wait_for_running(
    bridge: &DaemonBridge,
    events: &mut mpsc::UnboundedReceiver<BridgeEvent>,
    context: &str,
) -> ConnectionMetadata {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "{context}: timed out waiting for Running (phase {:?})",
            bridge.phase()
        );
        let event = timeout(remaining, events.recv())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "{context}: timed out waiting for Running (phase {:?})",
                    bridge.phase()
                )
            })
            .unwrap_or_else(|| panic!("{context}: bridge event stream closed"));
        match event {
            BridgeEvent::Daemon(Event::SessionState {
                state: ProcessState::Running,
                metadata: Some(metadata),
                ..
            }) => return metadata,
            BridgeEvent::Daemon(Event::SessionState {
                state: ProcessState::Error { message },
                ..
            }) => panic!("{context}: session failed: {message}"),
            BridgeEvent::Phase(BridgePhase::Failed { manual_retry }) => {
                panic!("{context}: bridge failed (manual_retry={manual_retry})");
            }
            _ => {}
        }
    }
}

async fn wait_for_stopped(bridge: &DaemonBridge, context: &str) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let status = bridge
            .daemon_status()
            .await
            .unwrap_or_else(|err| panic!("{context}: daemon_status failed: {err}"));
        match &status.session.state {
            ProcessState::Stopped => return,
            ProcessState::Error { message } => panic!("{context}: session failed: {message}"),
            other => {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "{context}: timed out waiting for Stopped; state={other:?}"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

async fn wait_for_file(path: &Path, context: &str) -> String {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        if let Ok(text) = fs::read_to_string(path) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{context}: timed out waiting for {}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Sequential GTK -> GPUI -> GTK profile compatibility and rollback rehearsal
/// through an isolated daemon fixture.
///
/// Proves that shared daemon settings, subscriptions, manual nodes, routing
/// rules, stable IDs, untouched settings fields, instance stamps, and UI vs
/// daemon lock ownership round-trip cleanly across frontend handoffs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sequential_gtk_gpui_gtk_profile_roundtrip_and_lock_release() {
    let mut h = Harness::start().await;
    let paths = h.dirs.paths.clone();
    let socket = h.dirs.socket.clone();
    assert!(matches!(
        InstanceLock::acquire_daemon(&paths),
        Err(InstanceError::LockHeld { .. })
    ));

    let node_id = Uuid::new_v4();
    let manual_id = Uuid::new_v4();
    let rule_id = Uuid::new_v4();
    let sub_path = h.dirs.root.join("subscription.txt");
    let rule = RoutingRule {
        id: rule_id,
        match_condition: RuleMatch::Domain {
            pattern: "example.org".to_string(),
        },
        action: RuleAction::Proxy,
        enabled: true,
        group: Some("gtk-seed".to_string()),
        via_node: None,
    };

    // Step 1: GTK session seeds profile, edits settings/data, and exits cleanly.
    let sub_id = {
        let mut gtk = BridgeSession::open(&paths, &socket).await;
        assert!(matches!(
            InstanceLock::acquire_ui(&paths),
            Err(InstanceError::LockHeld { .. })
        ));
        let mut stamp = InstanceStamp::load_or_create(&paths).expect("gtk load stamp");
        assert_eq!(
            check_compatibility(&stamp, paths.profile()),
            CompatibilityResult::Match
        );
        stamp.update_started(&paths).expect("gtk update stamp");
        gtk.wait_ready("gtk seed").await;

        let mut settings = (*gtk.bridge.settings_snapshot().expect("gtk load settings")).clone();
        settings.socks_port = 10910;
        settings.http_port = 10911;
        settings.language = Language::Russian;
        let saved = await_receipt(
            gtk.bridge.enqueue_save_settings(settings),
            "gtk save settings",
        )
        .await;
        assert_eq!(saved.socks_port, 10910);

        let added = await_receipt(
            gtk.bridge.subscription_add(
                "Primary Sub".to_string(),
                SubscriptionSource::File {
                    path: sub_path.to_string_lossy().into_owned(),
                },
            ),
            "gtk add subscription",
        )
        .await;
        let sub_id = Uuid::parse_str(&added.id).expect("subscription id");
        let (expected, subs) = gtk
            .bridge
            .subscriptions_view()
            .expect("gtk load subscriptions");
        let mut sub = (*subs)
            .iter()
            .find(|sub| sub.id == sub_id)
            .cloned()
            .expect("added subscription");
        sub.use_imported_profile = false;
        sub.nodes = vec![SubscriptionNode::with_id(
            node_id,
            sample_vless("Alpha", "198.51.100.1", 443),
            true,
        )];
        await_receipt(
            gtk.bridge.subscription_update(sub, expected),
            "gtk save subscription nodes",
        )
        .await;

        let manual = ManualNode::with_id(
            manual_id,
            sample_vless("Manual One", "198.51.100.2", 8443),
            true,
        );
        await_receipt(gtk.bridge.manual_node_add(manual), "gtk save manual node").await;

        let mut rules = RoutingRuleSet::new();
        rules.add_validated(rule.clone()).expect("add rule");
        await_receipt(
            gtk.bridge.enqueue_save_routing_rules(rules),
            "gtk save routing rules",
        )
        .await;
        sub_id
    };
    let ui_released = InstanceLock::acquire_ui(&paths).expect("ui lock released after gtk exit");
    drop(ui_released);

    // Step 2: GPUI session opens the same profile, confirms lock release,
    // mutates one field and adds one routing rule while keeping untouched
    // values and IDs.
    {
        let mut gpui = BridgeSession::open(&paths, &socket).await;
        let mut stamp = InstanceStamp::load_or_create(&paths).expect("gpui load stamp");
        assert_eq!(
            check_compatibility(&stamp, paths.profile()),
            CompatibilityResult::Match
        );
        stamp.update_started(&paths).expect("gpui update stamp");
        gpui.wait_ready("gpui handoff").await;

        let settings = gpui.bridge.settings_snapshot().expect("gpui load settings");
        assert_eq!(settings.socks_port, 10910);
        assert_eq!(settings.http_port, 10911);
        assert_eq!(settings.language, Language::Russian);

        let subs = gpui
            .bridge
            .subscriptions_snapshot()
            .expect("gpui load subscriptions");
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].id, sub_id);
        assert_eq!(subs[0].nodes[0].id, node_id);

        let manuals = gpui
            .bridge
            .manual_nodes_snapshot()
            .expect("gpui load manual nodes");
        assert!(
            manuals.iter().any(|manual| manual.id == manual_id),
            "manual node missing: {manuals:?}"
        );

        let rules = gpui
            .bridge
            .routing_rules_snapshot()
            .expect("gpui load routing rules");
        assert_eq!(rules.rules().len(), 1);
        assert_eq!(rules.rules()[0].id, rule_id);
        let mut next_rules = (*rules).clone();
        let gpui_rule = RoutingRule {
            id: Uuid::new_v4(),
            match_condition: RuleMatch::IpCidr {
                cidr: "203.0.113.0/24".parse().expect("valid cidr"),
            },
            action: RuleAction::Direct,
            enabled: true,
            group: Some("gpui-edit".to_string()),
            via_node: None,
        };
        next_rules.add_validated(gpui_rule).expect("gpui add rule");
        await_receipt(
            gpui.bridge.enqueue_save_routing_rules(next_rules),
            "gpui save routing rules",
        )
        .await;

        let mut next_settings = (*settings).clone();
        next_settings.socks_port = 10920;
        await_receipt(
            gpui.bridge.enqueue_save_settings(next_settings),
            "gpui save settings",
        )
        .await;
    }
    let ui_released = InstanceLock::acquire_ui(&paths).expect("ui lock released after gpui exit");
    drop(ui_released);

    // Step 3: GTK rollback session reopens the profile, verifies lock release,
    // GPUI edits preserved, untouched fields intact, and all IDs stable.
    {
        let mut gtk = BridgeSession::open(&paths, &socket).await;
        let mut stamp = InstanceStamp::load_or_create(&paths).expect("gtk rollback load stamp");
        assert_eq!(
            check_compatibility(&stamp, paths.profile()),
            CompatibilityResult::Match
        );
        stamp
            .update_started(&paths)
            .expect("gtk rollback update stamp");
        gtk.wait_ready("gtk rollback").await;

        let settings = gtk
            .bridge
            .settings_snapshot()
            .expect("rollback load settings");
        assert_eq!(settings.socks_port, 10920);
        assert_eq!(settings.http_port, 10911);
        assert_eq!(settings.language, Language::Russian);

        let subs = gtk
            .bridge
            .subscriptions_snapshot()
            .expect("rollback load subscriptions");
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].id, sub_id);
        assert_eq!(subs[0].nodes[0].id, node_id);

        let manuals = gtk
            .bridge
            .manual_nodes_snapshot()
            .expect("rollback load manual nodes");
        assert!(manuals.iter().any(|manual| manual.id == manual_id));

        let rules = gtk
            .bridge
            .routing_rules_snapshot()
            .expect("rollback load routing rules");
        assert_eq!(rules.rules().len(), 2);
        assert_eq!(rules.rules()[0].id, rule_id);
        assert_eq!(rules.rules()[0].group.as_deref(), Some("gtk-seed"));
        assert_eq!(rules.rules()[1].group.as_deref(), Some("gpui-edit"));
    }
    let ui_released =
        InstanceLock::acquire_ui(&paths).expect("ui lock released after gtk rollback exit");
    drop(ui_released);
    assert!(matches!(
        InstanceLock::acquire_daemon(&paths),
        Err(InstanceError::LockHeld { .. })
    ));
    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn external_cli_mutation_is_reflected_in_bridge_snapshot() {
    let mut h = Harness::start().await;
    let mut gui = BridgeSession::open(&h.dirs.paths, &h.dirs.socket).await;
    gui.wait_ready("cli reflection").await;
    let before = gui
        .bridge
        .manual_nodes_snapshot()
        .expect("initial manual nodes");
    assert!(
        before
            .iter()
            .any(|node| node.node.remark() == Some("fixture-node"))
    );

    let baseline = gui.bridge.revision();
    let uri = format!("vless://{FIXTURE_NODE_UUID}@127.0.0.1:443#cli-added");
    let out = h
        .dirs
        .ctl_json(&["node", "add", &uri, "--remark", "cli-added"])
        .await;
    assert!(
        out.status.success(),
        "v2ray-rsctl node add failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let revision = wait_for_snapshot(
        &gui.bridge,
        &mut gui.events,
        baseline,
        |bridge| {
            bridge
                .manual_nodes_snapshot()
                .map(|nodes| {
                    nodes
                        .iter()
                        .any(|node| node.node.remark() == Some("cli-added"))
                })
                .unwrap_or(false)
        },
        "external CLI mutation",
    )
    .await;
    let after = gui
        .bridge
        .manual_nodes_snapshot()
        .expect("reflected manual nodes");
    assert_eq!(after.len(), before.len() + 1);
    assert!(
        after
            .iter()
            .any(|node| node.node.remark() == Some("cli-added"))
    );
    assert!(
        revision > baseline,
        "observed revision {revision} did not advance past baseline {baseline}"
    );
    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_restart_reconnects_and_resyncs_snapshot() {
    let mut h = Harness::start().await;
    let mut gui = BridgeSession::open(&h.dirs.paths, &h.dirs.socket).await;
    gui.wait_ready("restart initial").await;
    let mut settings = (*gui
        .bridge
        .settings_snapshot()
        .expect("settings before restart"))
    .clone();
    settings.socks_port = 11910;
    settings.http_port = 11911;
    settings.language = Language::Russian;
    let saved = await_receipt(
        gui.bridge.enqueue_save_settings(settings),
        "save before restart",
    )
    .await;
    assert_eq!(saved.socks_port, 11910);

    let old_pid = h.pid();
    h.shutdown().await;
    let attempt = wait_for_reconnecting(&gui.bridge, &mut gui.events, "disconnect detection").await;
    assert!(attempt >= 1, "unexpected reconnect attempt {attempt}");
    h.restart().await;
    assert_ne!(h.pid(), old_pid);
    gui.wait_ready("reconnect").await;
    assert_eq!(gui.bridge.phase(), BridgePhase::Ready);

    let settings = gui
        .bridge
        .settings_snapshot()
        .expect("settings after reconnect");
    assert_eq!(settings.socks_port, 11910);
    assert_eq!(settings.http_port, 11911);
    assert_eq!(settings.language, Language::Russian);
    let status = gui
        .bridge
        .daemon_status()
        .await
        .expect("daemon status after reconnect");
    assert_eq!(status.pid, h.pid());

    let mut next_settings = (*settings).clone();
    next_settings.socks_port = 11920;
    let saved = await_receipt(
        gui.bridge.enqueue_save_settings(next_settings),
        "save after reconnect",
    )
    .await;
    assert_eq!(saved.socks_port, 11920);
    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_retry_after_bounded_reconnect_exhaustion_recovers() {
    async fn assert_rejected<T>(
        receipt: tokio::sync::oneshot::Receiver<Result<T, PersistenceError>>,
        context: &str,
    ) {
        match timeout(TIMEOUT, receipt).await {
            Ok(Ok(Err(_))) => {}
            Ok(Ok(Ok(_))) => panic!("{context}: mutation accepted while failed"),
            Ok(Err(err)) => panic!("{context}: receipt closed: {err}"),
            Err(_) => panic!("{context}: receipt timed out after {TIMEOUT:?}"),
        }
    }

    let mut h = Harness::start().await;
    let mut gui = BridgeSession::open(&h.dirs.paths, &h.dirs.socket).await;
    gui.wait_ready("manual retry initial").await;

    let old_pid = h.pid();
    h.shutdown().await;
    let manual_retry =
        wait_for_failed(&gui.bridge, &mut gui.events, "manual retry exhaustion").await;
    assert!(
        manual_retry,
        "exhausted reconnect must request manual retry"
    );
    assert_eq!(
        gui.bridge.phase(),
        BridgePhase::Failed { manual_retry: true }
    );

    let settings_before = gui
        .bridge
        .settings_snapshot()
        .expect("settings before failed mutation");
    let nodes_before = gui
        .bridge
        .manual_nodes_snapshot()
        .expect("manual nodes before failed mutation");

    h.restart().await;
    assert_ne!(h.pid(), old_pid, "restart must start a new daemon");
    assert_eq!(
        gui.bridge.phase(),
        BridgePhase::Failed { manual_retry: true },
        "restarted daemon must stay Failed until retry"
    );

    let mut rejected_settings = (*settings_before).clone();
    rejected_settings.socks_port = rejected_settings.socks_port.wrapping_add(1);
    assert_rejected(
        gui.bridge.enqueue_save_settings(rejected_settings),
        "settings mutation while failed",
    )
    .await;
    assert_rejected(
        gui.bridge
            .manual_node_add(ManualNode::new(sample_vless("rejected", "127.0.0.1", 443))),
        "manual node mutation while failed",
    )
    .await;
    assert_eq!(
        gui.bridge
            .settings_snapshot()
            .expect("settings after failed mutation"),
        settings_before,
        "rejected settings mutation changed the snapshot"
    );
    assert_eq!(
        gui.bridge
            .manual_nodes_snapshot()
            .expect("manual nodes after failed mutation"),
        nodes_before,
        "rejected manual node mutation changed the snapshot"
    );
    let _ = gui.bridge.flush().await;

    gui.bridge.retry();
    gui.wait_ready("manual retry").await;
    assert_eq!(gui.bridge.phase(), BridgePhase::Ready);
    let settings_after = gui
        .bridge
        .settings_snapshot()
        .expect("settings after retry");
    assert_eq!(settings_after, settings_before);
    let nodes_after = gui
        .bridge
        .manual_nodes_snapshot()
        .expect("manual nodes after retry");
    assert_eq!(nodes_after, nodes_before);
    let status = gui
        .bridge
        .daemon_status()
        .await
        .expect("daemon status after retry");
    assert_eq!(status.pid, h.pid());
    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detach_on_quit_leaves_daemon_session_running() {
    let mut h = Harness::start().await;
    let paths = h.dirs.paths.clone();
    let socket = h.dirs.socket.clone();
    let backend_pid_file = h.backend_pid_file.clone();

    {
        let mut gui = BridgeSession::open(&paths, &socket).await;
        gui.wait_ready("detach initial").await;
        let nodes = gui
            .bridge
            .manual_nodes_snapshot()
            .expect("manual nodes before connect");
        let node = nodes
            .iter()
            .find(|node| node.node.remark() == Some("fixture-node"))
            .expect("fixture-node present");
        let node_ref = ConnectionNodeRef::Manual { node_id: node.id };
        let started = gui
            .bridge
            .connect_node(node_ref)
            .await
            .expect("connect fixture node");
        assert!(
            matches!(
                started.state,
                ProcessState::Starting | ProcessState::Running
            ),
            "unexpected connect state: {:?}",
            started.state
        );
        let metadata = wait_for_running(&gui.bridge, &mut gui.events, "session running").await;
        assert_eq!(metadata.node_name, "fixture-node");
    }

    let ui_released = InstanceLock::acquire_ui(&paths).expect("ui lock released after GUI quits");
    drop(ui_released);
    assert!(matches!(
        InstanceLock::acquire_daemon(&paths),
        Err(InstanceError::LockHeld { .. })
    ));

    let backend_pid = wait_for_file(&backend_pid_file, "backend pid after detach")
        .await
        .parse::<i32>()
        .expect("backend pid");
    assert!(
        kill(Pid::from_raw(backend_pid), None).is_ok(),
        "backend process {backend_pid} must stay alive after GUI detach"
    );

    let mut observer = BridgeSession::open(&paths, &socket).await;
    observer.wait_ready("observer after detach").await;
    let status = observer
        .bridge
        .daemon_status()
        .await
        .expect("daemon status after detach");
    assert!(
        matches!(status.session.state, ProcessState::Running),
        "session must stay running after GUI detach: {:?}",
        status.session.state
    );
    let metadata = status.session.metadata.expect("running metadata");
    assert_eq!(metadata.node_name, "fixture-node");
    assert!(
        kill(Pid::from_raw(backend_pid), None).is_ok(),
        "backend process {backend_pid} exited with GUI detach"
    );

    let _ = observer.bridge.disconnect().await.expect("disconnect");
    wait_for_stopped(&observer.bridge, "disconnect after detach").await;
    h.shutdown().await;
}

/// A deliberately incompatible profile fixture must be rejected so rollback
/// safety regressions block promotion.
#[test]
fn incompatible_profile_fixture_is_rejected() {
    let dir = TempDir::new().expect("tempdir");
    let paths = AppPaths::for_profile_in(AppProfile::Production, dir.path());
    paths.ensure_dirs().expect("ensure dirs");

    let mut too_new = InstanceStamp::new(paths.profile(), &paths.profile().app_id());
    too_new.schema_version = CURRENT_SCHEMA_VERSION + 1;
    std::fs::write(
        paths.instance_stamp_path(),
        serde_json::to_vec_pretty(&too_new).expect("serialize stamp"),
    )
    .expect("write stamp");

    let loaded = InstanceStamp::load_or_create(&paths).expect("load future stamp");
    assert_eq!(
        check_compatibility(&loaded, paths.profile()),
        CompatibilityResult::TooNew
    );

    let wrong_profile =
        InstanceStamp::new(&AppProfile::Development, &AppProfile::Development.app_id());
    assert_eq!(
        check_compatibility(&wrong_profile, paths.profile()),
        CompatibilityResult::IncompatibleProfile
    );
}
