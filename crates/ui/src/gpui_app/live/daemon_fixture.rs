//! Isolated `v2ray-rsd` fixture for GPUI renderer tests.

use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use v2ray_rs_core::models::{
    AppSettings, BackendConfig, BackendType, HealthCheckSettings, ManualNode, ProxyNode,
    RealDelaySettings, TransportSettings, TunConfig, VlessConfig,
};
use v2ray_rs_core::persistence::{AppPaths, save_manual_nodes, save_settings};
use v2ray_rs_core::profile::AppProfile;

pub(super) const STEP: Duration = Duration::from_secs(30);
pub(super) const FIXTURE_NODE_UUID: &str = "11111111-1111-4111-8111-111111111111";

pub(super) const FAKE_BACKEND: &str = r#"#!/bin/sh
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

pub(super) struct Fixture {
    pub paths: AppPaths,
    pub socket: PathBuf,
    pub backend_pid_file: PathBuf,
    pub socks_port: u16,
    _tmp: tempfile::TempDir,
    root: PathBuf,
    child: Child,
    notify: UnixDatagram,
    _listener: TcpListener,
}

fn write_executable(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub(super) fn daemon_binary_source() -> PathBuf {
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

pub(super) fn ctl_binary_source() -> PathBuf {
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

impl Fixture {
    pub(super) fn ctl_command(&self, args: &[&str]) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(ctl_binary_source());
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

    pub(super) fn start() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, &root);
        paths.ensure_dirs().unwrap();
        let socket = paths.daemon_socket_path().to_path_buf();
        let pid_file = root.join("v2ray-rsd.pid");
        let backend_pid_file = root.join("backend.pid");
        let fake_backend = root.join("bin/fake-xray");
        write_executable(&fake_backend, FAKE_BACKEND);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socks_port = listener.local_addr().unwrap().port();
        let settings = AppSettings {
            backend: BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(fake_backend),
                ..BackendConfig::default()
            },
            socks_port,
            http_port: if socks_port == 1081 { 1082 } else { 1081 },
            onboarding_complete: true,
            minimize_to_tray: false,
            notifications_enabled: false,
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
        save_settings(&paths, &settings).unwrap();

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
        save_manual_nodes(&paths, &[ManualNode::new(node)]).unwrap();

        let notify = UnixDatagram::bind(root.join("notify.sock")).unwrap();
        notify.set_nonblocking(true).unwrap();

        let stderr_log = std::fs::File::create(root.join("daemon.stderr")).unwrap();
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
            .arg(&socket)
            .arg("--pid-file")
            .arg(&pid_file)
            .arg("--log-level")
            .arg("info")
            .env("NOTIFY_SOCKET", root.join("notify.sock"))
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("xdg-config"))
            .env("XDG_DATA_HOME", root.join("xdg-data"))
            .env("XDG_CACHE_HOME", root.join("xdg-cache"))
            .env("XDG_STATE_HOME", root.join("xdg-state"))
            .env("XDG_RUNTIME_DIR", root.join("xdg-runtime"))
            .env("FAKE_BACKEND_PID_FILE", &backend_pid_file)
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
            .process_group(0);
        let child = command.spawn().expect("spawn v2ray-rsd");
        let mut fixture = Self {
            paths,
            socket,
            backend_pid_file,
            socks_port,
            _tmp: tmp,
            root,
            child,
            notify,
            _listener: listener,
        };
        fixture.wait_ready();
        fixture
    }

    pub(super) fn diagnostics(&self) -> String {
        let stderr = std::fs::read_to_string(self.root.join("daemon.stderr")).unwrap_or_default();
        let log = std::fs::read_to_string(self.paths.logs_dir().join("v2ray-rsd.log"))
            .unwrap_or_default();
        format!("stderr={stderr:?} log={log:?}")
    }

    fn wait_ready(&mut self) {
        let deadline = Instant::now() + STEP;
        let mut buf = [0u8; 64];
        loop {
            while let Ok(read) = self.notify.recv(&mut buf) {
                if buf[..read].starts_with(b"READY=1") {
                    return;
                }
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                panic!(
                    "daemon exited before READY with {status}\n{}",
                    self.diagnostics()
                );
            }
            if Instant::now() >= deadline {
                panic!("daemon did not become ready\n{}", self.diagnostics());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let pid = self.child.id();
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(-(pid as i32)),
            nix::sys::signal::Signal::SIGKILL,
        );
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
