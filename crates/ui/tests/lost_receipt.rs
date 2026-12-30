use std::fs::{self, File};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use tempfile::TempDir;
use tokio::net::UnixListener;
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout};
use v2ray_rs_core::instance::InstanceLock;
use v2ray_rs_core::models::{
    AppSettings, BackendConfig, BackendType, HealthCheckSettings, RealDelaySettings, TunConfig,
};
use v2ray_rs_core::persistence::{AppPaths, save_settings};
use v2ray_rs_core::profile::AppProfile;
use v2ray_rs_protocol::{FrameReader, FrameWriter, RawFrame};
use v2ray_rs_ui::{BridgeEvent, BridgePhase, DaemonBridge, DaemonTarget, ServiceRunner};

const TIMEOUT: Duration = Duration::from_secs(20);
const NODE_URI: &str = "vless://11111111-1111-4111-8111-111111111111@127.0.0.1:443#lost-receipt";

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

#[derive(Default)]
struct ProxyState {
    manual_node_import_requests: AtomicUsize,
    dropped_replies: AtomicUsize,
    subscribe_requests: AtomicUsize,
}

struct ForwardingProxy {
    socket: PathBuf,
    state: Arc<ProxyState>,
    shutdown_tx: watch::Sender<()>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl ForwardingProxy {
    fn start(socket: PathBuf, upstream_socket: PathBuf) -> Self {
        let listener = UnixListener::bind(&socket).expect("bind forwarding proxy socket");
        let state = Arc::new(ProxyState::default());
        let (shutdown_tx, shutdown_rx) = watch::channel(());
        let task_state = Arc::clone(&state);
        let task = tokio::spawn(proxy_accept_loop(
            listener,
            upstream_socket,
            task_state,
            shutdown_rx,
        ));
        Self {
            socket,
            state,
            shutdown_tx,
            task: Some(task),
        }
    }

    fn manual_node_import_requests(&self) -> usize {
        self.state
            .manual_node_import_requests
            .load(Ordering::SeqCst)
    }

    fn dropped_replies(&self) -> usize {
        self.state.dropped_replies.load(Ordering::SeqCst)
    }

    fn subscribe_requests(&self) -> usize {
        self.state.subscribe_requests.load(Ordering::SeqCst)
    }

    async fn shutdown(&mut self) {
        self.shutdown_tx.send_replace(());
        if let Some(task) = self.task.take() {
            let abort = task.abort_handle();
            if timeout(TIMEOUT, task).await.is_err() {
                abort.abort();
            }
        }
        let _ = fs::remove_file(&self.socket);
    }
}

impl Drop for ForwardingProxy {
    fn drop(&mut self) {
        self.shutdown_tx.send_replace(());
        let _ = fs::remove_file(&self.socket);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

async fn proxy_accept_loop(
    listener: UnixListener,
    upstream_socket: PathBuf,
    state: Arc<ProxyState>,
    mut shutdown_rx: watch::Receiver<()>,
) {
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            changed = shutdown_rx.changed() => {
                let _ = changed;
                break;
            }
            accepted = listener.accept() => match accepted {
                Ok((client, _)) => {
                    tasks.spawn(proxy_connection(
                        client,
                        upstream_socket.clone(),
                        Arc::clone(&state),
                    ));
                }
                Err(_) => break,
            },
            Some(joined) = tasks.join_next(), if !tasks.is_empty() => {
                let _ = joined;
            }
        }
    }
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}

async fn proxy_connection(client: UnixStream, upstream_socket: PathBuf, state: Arc<ProxyState>) {
    let upstream = match UnixStream::connect(&upstream_socket).await {
        Ok(stream) => stream,
        Err(_) => return,
    };
    let (client_read, client_write) = client.into_split();
    let (daemon_read, daemon_write) = upstream.into_split();
    let client_to_daemon = relay_client_to_daemon(client_read, daemon_write, Arc::clone(&state));
    let daemon_to_client = relay_daemon_to_client(daemon_read, client_write, state);
    tokio::select! {
        _ = client_to_daemon => {}
        _ = daemon_to_client => {}
    }
}

async fn relay_client_to_daemon(
    read: OwnedReadHalf,
    write: OwnedWriteHalf,
    state: Arc<ProxyState>,
) {
    let mut reader = FrameReader::new(read);
    let mut writer = FrameWriter::new(write);
    loop {
        let raw = match reader.read_raw().await {
            Ok(Some(raw)) => raw,
            Ok(None) | Err(_) => return,
        };
        if let RawFrame::Request(request) = &raw {
            match request.method.as_str() {
                "manual_node_import" => {
                    state
                        .manual_node_import_requests
                        .fetch_add(1, Ordering::SeqCst);
                }
                "subscribe" => {
                    state.subscribe_requests.fetch_add(1, Ordering::SeqCst);
                }
                _ => {}
            }
        }
        let frame = match raw.into_frame() {
            Ok(frame) => frame,
            Err(_) => return,
        };
        if writer.write_frame(&frame).await.is_err() {
            return;
        }
    }
}

async fn relay_daemon_to_client(
    read: OwnedReadHalf,
    write: OwnedWriteHalf,
    state: Arc<ProxyState>,
) {
    let mut reader = FrameReader::new(read);
    let mut writer = FrameWriter::new(write);
    loop {
        let raw = match reader.read_raw().await {
            Ok(Some(raw)) => raw,
            Ok(None) | Err(_) => return,
        };
        let drop_reply = matches!(
            &raw,
            RawFrame::Response(response)
                if response.method.as_deref() == Some("manual_node_import")
        );
        if drop_reply {
            state.dropped_replies.fetch_add(1, Ordering::SeqCst);
            return;
        }
        let frame = match raw.into_frame() {
            Ok(frame) => frame,
            Err(_) => return,
        };
        if writer.write_frame(&frame).await.is_err() {
            return;
        }
    }
}

fn write_script(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create fixture script dir");
    }
    fs::write(path, body).expect("write fixture script");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .expect("make fixture script executable");
}

struct Fixture {
    root: PathBuf,
    paths: AppPaths,
    daemon_socket: PathBuf,
    proxy_socket: PathBuf,
    pid_file: PathBuf,
    notify: UnixDatagram,
    child: Child,
    reaped: bool,
    proxy: ForwardingProxy,
    _socks_listener: TcpListener,
    _tmp: TempDir,
}

impl Fixture {
    async fn start() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().to_path_buf();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("private temp root");
        let paths = AppPaths::for_profile_in(AppProfile::Test, &root);
        paths.ensure_dirs().expect("workspace dirs");
        let daemon_socket = paths.daemon_socket_path().to_path_buf();
        let proxy_socket = root.join("bridge-proxy.sock");
        let pid_file = root.join("v2ray-rsd.pid");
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
        save_settings(&paths, &settings).expect("save fixture settings");

        let notify = UnixDatagram::bind(root.join("notify.sock")).expect("bind notify socket");
        notify.set_nonblocking(true).expect("nonblocking notify");
        let child = spawn_daemon(&root, &paths, &daemon_socket, &pid_file, &backend_pid_file);
        let proxy = ForwardingProxy::start(proxy_socket.clone(), daemon_socket.clone());
        let mut fixture = Self {
            root,
            paths,
            daemon_socket,
            proxy_socket,
            pid_file,
            notify,
            child,
            reaped: false,
            proxy,
            _socks_listener: socks_listener,
            _tmp: tmp,
        };
        fixture.wait_ready().await;
        fixture
    }

    fn pid(&self) -> u32 {
        self.child.id().expect("daemon pid")
    }

    fn diagnostics(&self) -> String {
        let stderr = fs::read_to_string(self.root.join("daemon.stderr")).unwrap_or_default();
        let log =
            fs::read_to_string(self.paths.logs_dir().join("v2ray-rsd.log")).unwrap_or_default();
        format!("stderr={stderr:?} log={log:?}")
    }

    async fn wait_ready(&mut self) {
        let deadline = Instant::now() + TIMEOUT;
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
                        Instant::now() < deadline,
                        "timed out waiting for READY=1\n{}",
                        self.diagnostics()
                    );
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(err) => panic!("read readiness datagram: {err}"),
            }
        }
    }

    async fn wait_exit(&mut self, limit: Duration) -> std::process::ExitStatus {
        let deadline = Instant::now() + limit;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.reaped = true;
                    return status;
                }
                Ok(None) if Instant::now() < deadline => {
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
        let pid = self.pid();
        kill(Pid::from_raw(pid as i32), Signal::SIGTERM)
            .unwrap_or_else(|err| panic!("signal daemon {pid}: {err}"));
        let status = self.wait_exit(TIMEOUT).await;
        assert_eq!(
            status.code(),
            Some(0),
            "daemon SIGTERM exit\n{}",
            self.diagnostics()
        );
        assert!(
            !self.daemon_socket.exists(),
            "daemon socket must be removed on exit: {}",
            self.daemon_socket.display()
        );
        assert!(
            !self.pid_file.exists(),
            "pid file must be removed on exit: {}",
            self.pid_file.display()
        );
        self.proxy.shutdown().await;
        assert!(
            !self.proxy_socket.exists(),
            "proxy socket must be removed on shutdown: {}",
            self.proxy_socket.display()
        );
    }
}

impl Drop for Fixture {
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

fn spawn_daemon(
    root: &Path,
    paths: &AppPaths,
    socket: &Path,
    pid_file: &Path,
    backend_pid_file: &Path,
) -> Child {
    let stderr_log = File::create(root.join("daemon.stderr")).expect("create daemon stderr log");
    let mut command = Command::new(daemon_binary_source());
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
        .arg(socket)
        .arg("--pid-file")
        .arg(pid_file)
        .arg("--log-level")
        .arg("info")
        .env("NOTIFY_SOCKET", root.join("notify.sock"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("xdg-config"))
        .env("XDG_DATA_HOME", root.join("xdg-data"))
        .env("XDG_CACHE_HOME", root.join("xdg-cache"))
        .env("XDG_STATE_HOME", root.join("xdg-state"))
        .env("XDG_RUNTIME_DIR", root.join("xdg-runtime"))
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

async fn wait_for_ready(
    bridge: &DaemonBridge,
    events: &mut mpsc::UnboundedReceiver<BridgeEvent>,
    context: &str,
) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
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
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn committed_manual_node_import_reply_loss_does_not_duplicate_mutation() {
    let mut fixture = Fixture::start().await;
    let paths = fixture.paths.clone();
    let target_socket = fixture.proxy_socket.clone();
    let ui_lock = InstanceLock::acquire_ui(&paths).expect("acquire UI lock");
    let target = DaemonTarget::for_socket(target_socket, &paths);
    let runner = ServiceRunner::default();
    let (bridge, mut events) = runner.spawn_bridge(tokio::runtime::Handle::current(), target);

    wait_for_ready(&bridge, &mut events, "lost receipt initial").await;
    assert_eq!(bridge.phase(), BridgePhase::Ready);
    assert!(
        bridge
            .manual_nodes_snapshot()
            .expect("initial manual nodes")
            .is_empty(),
        "fixture must start without manual nodes"
    );
    let baseline_revision = bridge.revision();

    let receipt = bridge.manual_node_import(NODE_URI.to_string(), None);
    match timeout(TIMEOUT, receipt).await {
        Ok(Ok(Err(_))) => {}
        Ok(Ok(Ok(_))) => {
            panic!("manual node import receipt unexpectedly succeeded after reply drop")
        }
        Ok(Err(err)) => panic!("manual node import receipt closed without result: {err}"),
        Err(_) => panic!("manual node import receipt did not fail within {TIMEOUT:?}"),
    }

    assert_eq!(
        fixture.proxy.manual_node_import_requests(),
        1,
        "mutation request must be forwarded to the daemon once"
    );
    assert_eq!(
        fixture.proxy.dropped_replies(),
        1,
        "proxy must drop the committed manual node import reply"
    );

    let attempt = wait_for_reconnecting(&bridge, &mut events, "lost receipt").await;
    assert!(attempt >= 1, "unexpected reconnect attempt {attempt}");
    bridge.retry();
    wait_for_ready(&bridge, &mut events, "lost receipt resync").await;
    assert_eq!(bridge.phase(), BridgePhase::Ready);

    let nodes = bridge
        .manual_nodes_snapshot()
        .expect("resynced manual nodes");
    assert_eq!(
        nodes.len(),
        1,
        "resync must expose the committed manual node exactly once: {nodes:?}"
    );
    assert!(
        bridge.revision() > baseline_revision,
        "resynced revision {} did not advance past baseline {baseline_revision}",
        bridge.revision()
    );
    assert_eq!(
        fixture.proxy.manual_node_import_requests(),
        1,
        "reconnect and resync must not replay the committed mutation"
    );
    assert_eq!(
        fixture.proxy.dropped_replies(),
        1,
        "only one mutation reply may be dropped"
    );
    assert_eq!(
        fixture.proxy.subscribe_requests(),
        2,
        "bridge must subscribe once initially and once after the forced reconnect"
    );

    drop(bridge);
    drop(runner);
    drop(ui_lock);
    fixture.shutdown().await;
}
