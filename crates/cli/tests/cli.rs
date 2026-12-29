use std::ffi::OsString;
use std::fs::{self, File};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt};
use tokio::net::{UnixDatagram, UnixListener};
use tokio::process::{Child, Command};
use tokio::time::timeout;
use v2ray_rs_core::models::{
    AppSettings, BackendConfig, BackendType, HealthCheckSettings, ManualNode, ProxyNode,
    RealDelaySettings, TransportSettings, TunConfig, VlessConfig,
};
use v2ray_rs_core::persistence::{AppPaths, save_manual_nodes, save_settings};
use v2ray_rs_core::profile::AppProfile;
use v2ray_rs_protocol::{
    ErrorBody, ExpectedIdentity, Frame, FrameReader, FrameWriter, HelloResponse, LogBatch,
    PROTOCOL_VERSION, Response, SubscribeResult, Success,
};

const TIMEOUT: Duration = Duration::from_secs(15);
const CLI_TIMEOUT: Duration = Duration::from_secs(20);
const BURST_LINES: u32 = 60_000;
const FIXTURE_NODE_UUID: &str = "11111111-1111-4111-8111-111111111111";
const SUB_ALPHA_UUID: &str = "22222222-2222-4222-8222-222222222222";
const SUB_BETA_UUID: &str = "33333333-3333-4333-8333-333333333333";
const MANUAL_UUID: &str = "44444444-4444-4444-8444-444444444444";
const DUP_ONE_UUID: &str = "55555555-5555-4555-8555-555555555555";
const DUP_TWO_UUID: &str = "66666666-6666-4666-8666-666666666666";
const CLOSED_UUID: &str = "77777777-7777-4777-8777-777777777777";
const URL_USER_SECRET: &str = "user-secret-token";
const URL_PATH_SECRET: &str = "path-secret-token";
const SECRET_URL_HOST: &str = "sub.fixture.invalid";
const FIXTURE_SECRETS: &[&str] = &[
    FIXTURE_NODE_UUID,
    SUB_ALPHA_UUID,
    SUB_BETA_UUID,
    MANUAL_UUID,
    DUP_ONE_UUID,
    DUP_TWO_UUID,
    CLOSED_UUID,
    URL_USER_SECRET,
    URL_PATH_SECRET,
];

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
    burst="${FAKE_BACKEND_BURST:-0}"
    if [ "$burst" -gt 0 ]; then
      yes 'fake-backend burst line' | head -n "$burst" || true
      if [ -n "${FAKE_BACKEND_DONE_FILE:-}" ]; then
        : > "$FAKE_BACKEND_DONE_FILE"
      fi
    fi
    while :; do
      sleep 0.05
    done
    ;;
esac
exit 1
"#;

const FAKE_ANTIDPI: &str = r#"#!/bin/sh
printf '%s %s\n' "$0" "$*" >> "${FAKE_HELPER_LOG:?}"
if [ "${1:-}" = "remove-rules" ]; then
  marker="${FAKE_ANTIDPI_MARKER:?}"
  if [ ! -e "$marker" ]; then
    : > "$marker"
    exit 1
  fi
  rm -f "${V2RAYRS_ANTIDPI_STATE:?}"
  exit 0
fi
exit 1
"#;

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

fn assert_stderr_clean(stderr: &str) {
    for secret in FIXTURE_SECRETS {
        assert!(
            !stderr.contains(secret),
            "stderr leaked fixture secret `{secret}`: {stderr}"
        );
    }
    assert!(
        !stderr.contains("http://") && !stderr.contains("https://"),
        "stderr carried a raw URL: {stderr}"
    );
}

fn stdout_text(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).expect("stdout is UTF-8")
}

fn stderr_text(out: &Output) -> String {
    let text = String::from_utf8(out.stderr.clone()).expect("stderr is UTF-8");
    assert_stderr_clean(&text);
    text
}

fn expect_exit(out: &Output, code: i32, context: &str) -> String {
    let stdout = stdout_text(out);
    let stderr = stderr_text(out);
    assert_eq!(
        out.status.code(),
        Some(code),
        "{context}: expected exit {code}\nstdout={stdout}\nstderr={stderr}"
    );
    stderr
}

fn expect_failure(out: &Output, code: i32, context: &str) -> String {
    let stderr = expect_exit(out, code, context);
    assert!(
        out.stdout.is_empty(),
        "{context}: failed command wrote stdout: {:?}",
        stdout_text(out)
    );
    stderr
}

fn parse_json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|err| {
        panic!(
            "parse stdout JSON: {err}\nstdout={:?}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

fn array<'a>(value: &'a Value, context: &str) -> &'a Vec<Value> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("{context}: expected JSON array, got {value}"))
}

fn find_node<'a>(rows: &'a [Value], name: &str) -> &'a Value {
    rows.iter()
        .find(|row| row["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("node `{name}` missing from {rows:?}"))
}

async fn wait_for_file(dirs: &DirFixture, path: &Path, description: &str) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        if path.exists() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {description} at {}\n{}",
            path.display(),
            daemon_diagnostics(dirs)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn daemon_diagnostics(dirs: &DirFixture) -> String {
    let stderr = fs::read_to_string(dirs.root.join("daemon.stderr")).unwrap_or_default();
    let log = fs::read_to_string(dirs.paths.logs_dir().join("v2ray-rsd.log")).unwrap_or_default();
    format!("stderr={stderr:?} log={log:?}")
}

async fn wait_for_log_contains(dirs: &DirFixture, path: &Path, needle: &str) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        if let Ok(text) = fs::read_to_string(path)
            && text.contains(needle)
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for `{needle}` in {}\n{}",
            path.display(),
            daemon_diagnostics(dirs)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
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
        let socket = root.join("v2ray-rsd.sock");
        let pid_file = root.join("v2ray-rsd.pid");
        Self {
            _tmp: tmp,
            root,
            paths,
            socket,
            pid_file,
        }
    }

    fn cli_command(&self, json: bool, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_v2ray-rsctl"));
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
            .arg(&self.socket);
        if json {
            command.arg("--json");
        }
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

    async fn ctl(&self, args: &[&str]) -> Output {
        self.ctl_mode(false, args).await
    }

    async fn ctl_json(&self, args: &[&str]) -> Output {
        self.ctl_mode(true, args).await
    }

    async fn ctl_mode(&self, json: bool, args: &[&str]) -> Output {
        let mut command = self.cli_command(json, args);
        match timeout(CLI_TIMEOUT, command.output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(err)) => panic!("run v2ray-rsctl {args:?}: {err}"),
            Err(_) => panic!("v2ray-rsctl {args:?} timed out after {CLI_TIMEOUT:?}"),
        }
    }

    fn spawn_cli(&self, json: bool, args: &[&str]) -> Child {
        self.cli_command(json, args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|err| panic!("spawn v2ray-rsctl {args:?}: {err}"))
    }
}

struct StartOptions {
    burst_lines: u32,
    log_level: &'static str,
    antidpi_pending: bool,
}

impl Default for StartOptions {
    fn default() -> Self {
        Self {
            burst_lines: 0,
            log_level: "info",
            antidpi_pending: false,
        }
    }
}

struct Harness {
    dirs: DirFixture,
    notify: UnixDatagram,
    child: Child,
    reaped: bool,
    backend_pid_file: PathBuf,
    backend_done_file: PathBuf,
    helper_log: PathBuf,
    antidpi_marker: PathBuf,
    socks_port: u16,
    _socks_listener: TcpListener,
}

impl Harness {
    async fn start(options: StartOptions) -> Self {
        let dirs = DirFixture::new();
        let root = dirs.root.clone();
        let backend_pid_file = root.join("backend.pid");
        let backend_done_file = root.join("backend.done");
        let helper_log = root.join("helper-calls.log");
        let antidpi_marker = root.join("antidpi-marker");
        let fake_backend = root.join("bin/fake-xray");
        write_script(&fake_backend, FAKE_BACKEND);

        let helper_dir = root.join("helpers");
        let socks_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind fixture socks port");
        let socks_port = socks_listener
            .local_addr()
            .expect("fixture socks addr")
            .port();
        if options.antidpi_pending {
            let relocated = Path::new("/usr/local/lib/v2ray-rs/v2ray-rs-antidpi");
            assert!(
                !relocated.exists(),
                "refusing to run anti-DPI recovery test: {} exists and wins over PATH fixtures",
                relocated.display()
            );
            write_script(&helper_dir.join("v2ray-rs-antidpi"), FAKE_ANTIDPI);
            fs::write(
                dirs.paths.state_dir().join("antidpi.v1.json"),
                b"pending fixture journal\n",
            )
            .expect("write anti-DPI journal");
        }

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
            format!(
                "vless://{SUB_ALPHA_UUID}@127.0.0.1:443#alpha\nvless://{SUB_BETA_UUID}@127.0.0.1:443#beta\n"
            ),
        )
        .expect("write fixture subscription file");

        let daemon_source = daemon_binary_source();
        let daemon_dir = root.join("daemon-bin");
        fs::create_dir_all(&daemon_dir).expect("create daemon bin dir");
        let daemon_bin = daemon_dir.join("v2ray-rsd");
        fs::copy(&daemon_source, &daemon_bin).unwrap_or_else(|err| {
            panic!(
                "copy daemon binary {} to {}: {err}",
                daemon_source.display(),
                daemon_bin.display()
            )
        });
        fs::set_permissions(&daemon_bin, fs::Permissions::from_mode(0o755))
            .expect("make daemon executable");

        let notify_path = root.join("notify.sock");
        let notify = UnixDatagram::bind(&notify_path).expect("bind notify socket");
        let stderr_log =
            File::create(root.join("daemon.stderr")).expect("create daemon stderr log");

        let mut path_env = OsString::new();
        if options.antidpi_pending {
            path_env.push(helper_dir.as_os_str());
            path_env.push(":");
        }
        if let Some(old) = std::env::var_os("PATH") {
            path_env.push(old);
        }

        let mut command = Command::new(&daemon_bin);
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
            .arg(options.log_level)
            .env("NOTIFY_SOCKET", &notify_path)
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("xdg-config"))
            .env("XDG_DATA_HOME", root.join("xdg-data"))
            .env("XDG_CACHE_HOME", root.join("xdg-cache"))
            .env("XDG_STATE_HOME", root.join("xdg-state"))
            .env("XDG_RUNTIME_DIR", root.join("xdg-runtime"))
            .env("PATH", path_env)
            .env("FAKE_BACKEND_PID_FILE", &backend_pid_file)
            .env("FAKE_BACKEND_DONE_FILE", &backend_done_file)
            .env("FAKE_BACKEND_BURST", options.burst_lines.to_string())
            .env("FAKE_HELPER_LOG", &helper_log)
            .env("FAKE_ANTIDPI_MARKER", &antidpi_marker)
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
        let child = command.spawn().expect("spawn v2ray-rsd");

        let mut harness = Self {
            dirs,
            notify,
            child,
            reaped: false,
            backend_pid_file,
            backend_done_file,
            helper_log,
            antidpi_marker,
            socks_port,
            _socks_listener: socks_listener,
        };
        harness.wait_ready().await;
        harness
    }

    fn pid(&self) -> u32 {
        self.child.id().expect("daemon pid")
    }

    fn diagnostics(&self) -> String {
        daemon_diagnostics(&self.dirs)
    }

    async fn wait_ready(&mut self) {
        let mut buf = [0u8; 64];
        let result = timeout(TIMEOUT, self.notify.recv(&mut buf)).await;
        let n = match result {
            Ok(Ok(n)) => n,
            Ok(Err(err)) => panic!("read readiness datagram: {err}"),
            Err(_) => panic!("timed out waiting for READY=1: {}", self.diagnostics()),
        };
        assert_eq!(
            &buf[..n],
            b"READY=1",
            "unexpected readiness datagram: {}",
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
        assert!(!self.reaped, "daemon already reaped");
        self.signal(libc::SIGTERM);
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
}

impl Drop for Harness {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        let pid = self.child.id().map(|pid| pid as libc::pid_t);
        if let Some(pid) = pid {
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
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
}

async fn wait_for_session_state(dirs: &DirFixture, target: &str) -> Value {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let out = dirs.ctl_json(&["status"]).await;
        expect_exit(&out, 0, "status poll");
        let status = parse_json(&out);
        if status["session"]["state"]["state"].as_str() == Some(target) {
            return status;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for session state {target}; last={status}\n{}",
            daemon_diagnostics(dirs)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn read_request<R: AsyncRead + Unpin>(
    reader: &mut FrameReader<R>,
) -> v2ray_rs_protocol::Request {
    match reader.read_frame().await.expect("read request frame") {
        Some(Frame::Request(request)) => request,
        other => panic!("expected request frame, got {other:?}"),
    }
}

#[tokio::test]
async fn unreachable_socket_exits_3() {
    let dirs = DirFixture::new();
    let out = dirs.ctl_json(&["status"]).await;
    let stderr = expect_failure(&out, 3, "unreachable status --json");
    assert!(
        stderr.contains("cannot reach daemon"),
        "unexpected stderr: {stderr}"
    );
    let out = dirs.ctl(&["status"]).await;
    let stderr = expect_failure(&out, 3, "unreachable status");
    assert!(
        stderr.contains("cannot reach daemon") || stderr.contains("socket not found"),
        "unexpected stderr: {stderr}"
    );
}

#[tokio::test]
async fn peer_close_and_version_mismatch_exit_4() {
    let dirs = DirFixture::new();
    let listener = UnixListener::bind(&dirs.socket).expect("bind version mismatch mock");
    let server = tokio::spawn(async move {
        let (stream, _) = listener
            .accept()
            .await
            .expect("accept version mismatch peer");
        let (read_half, write_half) = stream.into_split();
        let mut reader = FrameReader::new(read_half);
        let mut writer = FrameWriter::new(write_half);
        let request = read_request(&mut reader).await;
        let response = Response::error(
            request.id,
            Some("hello".into()),
            ErrorBody::version_mismatch(),
        );
        writer
            .write_frame(&Frame::Response(response))
            .await
            .expect("write version mismatch response");
    });
    let out = dirs.ctl_json(&["status"]).await;
    let stderr = expect_failure(&out, 4, "version mismatch hello");
    assert!(
        stderr.contains("daemon rejected authorization"),
        "unexpected stderr: {stderr}"
    );
    assert!(
        stderr.contains("protocol version"),
        "unexpected stderr: {stderr}"
    );
    timeout(TIMEOUT, server)
        .await
        .expect("version mismatch mock timed out")
        .expect("version mismatch mock task");

    let dirs = DirFixture::new();
    let listener = UnixListener::bind(&dirs.socket).expect("bind peer close mock");
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept closing peer");
        let (read_half, write_half) = stream.into_split();
        let mut reader = FrameReader::new(read_half);
        let _request = read_request(&mut reader).await;
        drop(write_half);
    });
    let out = dirs.ctl_json(&["status"]).await;
    let stderr = expect_failure(&out, 4, "peer closed before hello");
    assert!(
        stderr.contains("daemon rejected authorization"),
        "unexpected stderr: {stderr}"
    );
    assert!(
        stderr.contains("closed the connection"),
        "unexpected stderr: {stderr}"
    );
    timeout(TIMEOUT, server)
        .await
        .expect("peer close mock timed out")
        .expect("peer close mock task");
}

#[tokio::test]
async fn invalid_inputs_exit_2() {
    let mut h = Harness::start(StartOptions::default()).await;
    let out = h.dirs.ctl_json(&["node", "add", "not-a-uri"]).await;
    let stderr = expect_failure(&out, 2, "invalid proxy URI");
    assert!(
        stderr.contains("invalid proxy URI"),
        "unexpected stderr: {stderr}"
    );

    let baseline = h.dirs.root.join("settings-baseline.toml");
    let baseline_arg = baseline.to_string_lossy().into_owned();
    let out = h.dirs.ctl(&["settings", "export", &baseline_arg]).await;
    expect_exit(&out, 0, "export baseline settings");
    let baseline_text = fs::read_to_string(&baseline).expect("read baseline settings");
    let socks_line = format!("socks_port = {}", h.socks_port);
    assert!(
        baseline_text.contains(&socks_line),
        "unexpected baseline TOML (missing `{socks_line}`):\n{baseline_text}"
    );
    let bad = h.dirs.root.join("settings-bad.toml");
    let bad_text = baseline_text.replacen(&socks_line, "socks_port = 0", 1);
    assert_ne!(bad_text, baseline_text, "socks_port line was not replaced");
    fs::write(&bad, bad_text).expect("write bad settings TOML");
    let bad_arg = bad.to_string_lossy().into_owned();
    let out = h.dirs.ctl_json(&["settings", "import", &bad_arg]).await;
    let stderr = expect_failure(&out, 2, "invalid settings import");
    assert!(stderr.contains("proxy port"), "unexpected stderr: {stderr}");

    let oversize = h.dirs.root.join("settings-oversize.toml");
    fs::write(&oversize, vec![b'a'; 1024 * 1024 + 1]).expect("write oversized settings");
    let oversize_arg = oversize.to_string_lossy().into_owned();
    let out = h
        .dirs
        .ctl_json(&["settings", "import", &oversize_arg])
        .await;
    let stderr = expect_failure(&out, 2, "oversized settings import");
    assert!(
        stderr.contains("exceeds 1 MiB"),
        "unexpected stderr: {stderr}"
    );

    let after = h.dirs.root.join("settings-after.toml");
    let after_arg = after.to_string_lossy().into_owned();
    let out = h.dirs.ctl(&["settings", "export", &after_arg]).await;
    expect_exit(&out, 0, "export after rejected import");
    assert_eq!(
        fs::read_to_string(&after).expect("read settings after rejected import"),
        baseline_text,
        "rejected settings import must leave settings unchanged"
    );
    h.shutdown().await;
}

#[tokio::test]
async fn subscription_add_refresh_list_rm() {
    let mut h = Harness::start(StartOptions::default()).await;
    let file = h.dirs.root.join("subscription.txt");
    let file_arg = file.to_string_lossy().into_owned();
    let out = h
        .dirs
        .ctl_json(&["sub", "add", "local", "--file", &file_arg])
        .await;
    expect_exit(&out, 0, "sub add --file");
    let added = parse_json(&out);
    assert_eq!(added["name"], "local");
    assert_eq!(added["node_count"], 0);

    let out = h.dirs.ctl_json(&["sub", "refresh", "local"]).await;
    expect_exit(&out, 0, "sub refresh local");
    let refreshed = parse_json(&out);
    let rows = array(&refreshed, "sub refresh output");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "local");
    assert_eq!(rows[0]["node_count"], 2);
    assert_eq!(rows[0]["added"], 2);
    assert_eq!(rows[0]["removed"], 0);
    assert_eq!(rows[0]["unchanged"], 0);

    let out = h.dirs.ctl_json(&["sub", "refresh"]).await;
    expect_exit(&out, 0, "sub refresh all");
    let refreshed = parse_json(&out);
    let rows = array(&refreshed, "sub refresh all output");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["unchanged"], 2);

    let out = h.dirs.ctl_json(&["node", "list"]).await;
    expect_exit(&out, 0, "node list after refresh");
    let nodes = parse_json(&out);
    let rows = array(&nodes, "node list output");
    let alpha = find_node(rows, "alpha");
    assert_eq!(alpha["kind"], "subscription");
    assert_eq!(alpha["subscription"], "local");
    assert_eq!(alpha["address"], "127.0.0.1");
    assert_eq!(alpha["port"], 443);
    assert_eq!(alpha["enabled"], true);
    find_node(rows, "beta");

    let secret_url = format!(
        "https://{URL_USER_SECRET}@{SECRET_URL_HOST}/{URL_PATH_SECRET}?token={URL_PATH_SECRET}"
    );
    let out = h
        .dirs
        .ctl_json(&["sub", "add", "remote", &secret_url])
        .await;
    expect_exit(&out, 0, "sub add URL");
    let stdout = stdout_text(&out);
    for secret in FIXTURE_SECRETS {
        assert!(
            !stdout.contains(secret),
            "sub add URL stdout leaked `{secret}`: {stdout}"
        );
    }
    assert!(
        stdout.contains(SECRET_URL_HOST),
        "sub add URL must keep the host: {stdout}"
    );

    let out = h.dirs.ctl_json(&["sub", "list"]).await;
    expect_exit(&out, 0, "sub list --json");
    let stdout = stdout_text(&out);
    for secret in FIXTURE_SECRETS {
        assert!(
            !stdout.contains(secret),
            "sub list stdout leaked `{secret}`: {stdout}"
        );
    }
    assert!(
        stdout.contains(SECRET_URL_HOST),
        "sub list lost host: {stdout}"
    );
    let listed = parse_json(&out);
    let rows = array(&listed, "sub list output");
    assert!(rows.iter().any(|row| row["name"] == "remote"));
    assert!(rows.iter().any(|row| row["name"] == "local"));

    let out = h.dirs.ctl(&["sub", "list"]).await;
    expect_exit(&out, 0, "sub list human");
    let stdout = stdout_text(&out);
    for secret in FIXTURE_SECRETS {
        assert!(
            !stdout.contains(secret),
            "sub list human stdout leaked `{secret}`: {stdout}"
        );
    }
    assert!(
        stdout.contains(SECRET_URL_HOST),
        "sub list lost host: {stdout}"
    );

    let out = h.dirs.ctl_json(&["sub", "rm", "remote"]).await;
    expect_exit(&out, 0, "sub rm remote");
    let out = h.dirs.ctl_json(&["sub", "rm", "local"]).await;
    expect_exit(&out, 0, "sub rm local");
    let out = h.dirs.ctl_json(&["sub", "list"]).await;
    expect_exit(&out, 0, "sub list after rm");
    let listed = parse_json(&out);
    assert!(array(&listed, "empty sub list").is_empty());
    h.shutdown().await;
}

#[tokio::test]
async fn manual_node_lifecycle() {
    let mut h = Harness::start(StartOptions::default()).await;
    let uri = format!("vless://{MANUAL_UUID}@127.0.0.1:443#manual-one");
    let out = h
        .dirs
        .ctl_json(&["node", "add", &uri, "--remark", "manual-one"])
        .await;
    expect_exit(&out, 0, "node add manual-one");
    let stdout = stdout_text(&out);
    for secret in FIXTURE_SECRETS {
        assert!(
            !stdout.contains(secret),
            "node add stdout leaked `{secret}`: {stdout}"
        );
    }
    let added = parse_json(&out);
    assert_eq!(added["name"], "manual-one");
    assert_eq!(added["kind"], "manual");
    assert_eq!(added["protocol"], "vless");
    assert_eq!(added["address"], "127.0.0.1");
    assert_eq!(added["port"], 443);
    assert_eq!(added["enabled"], true);
    let id = added["id"].as_str().expect("node id").to_string();

    let out = h.dirs.ctl_json(&["node", "disable", &id]).await;
    expect_exit(&out, 0, "node disable by id");
    let out = h.dirs.ctl_json(&["node", "list"]).await;
    expect_exit(&out, 0, "node list after disable");
    let listed = parse_json(&out);
    let rows = array(&listed, "node list output");
    assert_eq!(find_node(rows, "manual-one")["enabled"], false);
    find_node(rows, "fixture-node");

    let out = h.dirs.ctl_json(&["node", "enable", "manual-one"]).await;
    expect_exit(&out, 0, "node enable by name");
    let out = h.dirs.ctl_json(&["node", "list"]).await;
    expect_exit(&out, 0, "node list after enable");
    let listed = parse_json(&out);
    let rows = array(&listed, "node list output");
    assert_eq!(find_node(rows, "manual-one")["enabled"], true);

    let out = h.dirs.ctl_json(&["node", "rm", "manual-one"]).await;
    expect_exit(&out, 0, "node rm");
    let out = h.dirs.ctl_json(&["node", "list"]).await;
    expect_exit(&out, 0, "node list after rm");
    let listed = parse_json(&out);
    let rows = array(&listed, "node list output");
    assert!(
        rows.iter().all(|row| row["name"] != "manual-one"),
        "manual-one still present: {rows:?}"
    );
    h.shutdown().await;
}

#[tokio::test]
async fn subscription_node_toggle_and_rm() {
    let mut h = Harness::start(StartOptions::default()).await;
    let file = h.dirs.root.join("subscription.txt");
    let file_arg = file.to_string_lossy().into_owned();
    let out = h
        .dirs
        .ctl_json(&["sub", "add", "local", "--file", &file_arg])
        .await;
    expect_exit(&out, 0, "sub add local");
    let out = h.dirs.ctl_json(&["sub", "refresh", "local"]).await;
    expect_exit(&out, 0, "sub refresh local");

    let out = h.dirs.ctl_json(&["node", "disable", "local/alpha"]).await;
    expect_exit(&out, 0, "disable subscription node");
    let out = h.dirs.ctl_json(&["node", "list"]).await;
    expect_exit(&out, 0, "node list after disable");
    let listed = parse_json(&out);
    let rows = array(&listed, "node list output");
    assert_eq!(find_node(rows, "alpha")["enabled"], false);
    assert_eq!(find_node(rows, "beta")["enabled"], true);

    let out = h.dirs.ctl_json(&["node", "rm", "local/alpha"]).await;
    expect_exit(&out, 0, "rm subscription node");
    let out = h.dirs.ctl_json(&["node", "list"]).await;
    expect_exit(&out, 0, "node list after rm");
    let listed = parse_json(&out);
    let rows = array(&listed, "node list output");
    assert!(
        rows.iter().all(|row| row["name"] != "alpha"),
        "alpha still present: {rows:?}"
    );
    find_node(rows, "beta");
    h.shutdown().await;
}

#[tokio::test]
async fn ambiguous_selector_lists_candidates_and_keeps_session() {
    let mut h = Harness::start(StartOptions::default()).await;
    let mut ids = Vec::new();
    for uuid in [DUP_ONE_UUID, DUP_TWO_UUID] {
        let uri = format!("vless://{uuid}@127.0.0.1:443#dup");
        let out = h
            .dirs
            .ctl_json(&["node", "add", &uri, "--remark", "dup"])
            .await;
        expect_exit(&out, 0, "add duplicate remark node");
        let added = parse_json(&out);
        ids.push(added["id"].as_str().expect("added node id").to_string());
    }
    assert_ne!(ids[0], ids[1], "duplicate nodes must have distinct ids");
    let out = h.dirs.ctl_json(&["connect", "--node", "dup"]).await;
    let stderr = expect_failure(&out, 2, "ambiguous selector connect");
    assert!(
        stderr.contains("ambiguous node selector `dup`"),
        "unexpected stderr: {stderr}"
    );
    assert!(
        stderr.matches("manual/dup (").count() >= 2,
        "candidates missing from stderr: {stderr}"
    );
    for id in &ids {
        assert!(
            stderr.contains(id),
            "candidate id `{id}` missing from stderr: {stderr}"
        );
    }
    assert!(
        !h.backend_pid_file.exists(),
        "ambiguous connect must not start the backend"
    );
    let out = h.dirs.ctl_json(&["status"]).await;
    expect_exit(&out, 0, "status after ambiguous selector");
    let status = parse_json(&out);
    assert_eq!(status["session"]["state"]["state"], "stopped");
    h.shutdown().await;
}

#[tokio::test]
async fn connect_disconnect_status_roundtrip() {
    let mut h = Harness::start(StartOptions::default()).await;
    let uri = format!("vless://{MANUAL_UUID}@127.0.0.1:8443#roundtrip-node");
    let out = h
        .dirs
        .ctl_json(&["node", "add", &uri, "--remark", "roundtrip-node"])
        .await;
    expect_exit(&out, 0, "add roundtrip node");
    let out = h
        .dirs
        .ctl_json(&["connect", "--node", "roundtrip-node"])
        .await;
    expect_exit(&out, 0, "connect selected node");
    let started = parse_json(&out);
    assert_eq!(
        started["state"]["state"], "starting",
        "connect response must report starting: {started}"
    );
    let status = wait_for_session_state(&h.dirs, "running").await;
    assert_eq!(status["session"]["metadata"]["source"], "Manual");
    assert_eq!(status["session"]["metadata"]["node_name"], "roundtrip-node");
    assert_eq!(status["session"]["metadata"]["node_address"], "127.0.0.1");
    assert_eq!(status["session"]["metadata"]["node_port"], 8443);
    assert_eq!(status["recovery"]["state"], "clean");

    let out = h.dirs.ctl(&["status"]).await;
    expect_exit(&out, 0, "status human");
    let human = stdout_text(&out);
    assert!(human.contains("session: running"), "status: {human}");
    assert!(human.contains("node:"), "status: {human}");
    assert!(human.contains("roundtrip-node"), "status: {human}");
    assert!(human.contains("127.0.0.1:8443"), "status: {human}");
    assert!(human.contains("recovery: clean"), "status: {human}");

    let out = h.dirs.ctl(&["disconnect"]).await;
    expect_exit(&out, 0, "disconnect");
    assert!(
        stdout_text(&out).contains("session:"),
        "disconnect output missing session line: {}",
        stdout_text(&out)
    );
    let status = wait_for_session_state(&h.dirs, "stopped").await;
    assert_eq!(status["session"]["state"]["state"], "stopped");
    h.shutdown().await;
}

#[tokio::test]
async fn config_preview_is_redacted() {
    let mut h = Harness::start(StartOptions::default()).await;
    let out = h
        .dirs
        .ctl_json(&["config", "preview", "--node", "fixture-node"])
        .await;
    expect_exit(&out, 0, "config preview --json");
    let stdout = stdout_text(&out);
    assert!(
        !stdout.contains(FIXTURE_NODE_UUID),
        "config preview leaked node credential: {stdout}"
    );
    let preview = parse_json(&out);
    let outbound = &preview["outbounds"][0];
    assert_eq!(
        outbound["protocol"], "vless",
        "preview outbound: {outbound}"
    );
    assert_eq!(
        outbound["settings"]["address"], "127.0.0.1",
        "preview outbound: {outbound}"
    );
    let id = outbound["settings"]["id"]
        .as_str()
        .expect("xray vless user id at settings.id");
    assert_eq!(id, "********");

    let out = h
        .dirs
        .ctl(&["config", "preview", "--node", "fixture-node"])
        .await;
    expect_exit(&out, 0, "config preview human");
    let stdout = stdout_text(&out);
    assert!(
        !stdout.contains(FIXTURE_NODE_UUID),
        "human config preview leaked node credential: {stdout}"
    );
    assert!(
        stdout.contains("\"********\""),
        "human preview not masked: {stdout}"
    );
    h.shutdown().await;
}

#[tokio::test]
async fn settings_export_import_roundtrip() {
    let mut h = Harness::start(StartOptions::default()).await;
    let toml_path = h.dirs.root.join("settings-export.toml");
    let toml_arg = toml_path.to_string_lossy().into_owned();
    let out = h.dirs.ctl_json(&["settings", "export", &toml_arg]).await;
    expect_exit(&out, 0, "settings export toml");
    let exported = parse_json(&out);
    assert_eq!(exported["format"], "toml");
    assert_eq!(exported["path"], toml_arg);
    let toml_text = fs::read_to_string(&toml_path).expect("read exported TOML");
    let socks_line = format!("socks_port = {}", h.socks_port);
    let edited_toml = toml_text.replacen(&socks_line, "socks_port = 2090", 1);
    assert_ne!(
        edited_toml, toml_text,
        "socks_port line `{socks_line}` missing from export"
    );
    fs::write(&toml_path, edited_toml).expect("write edited TOML");

    let out = h.dirs.ctl(&["settings", "import", &toml_arg]).await;
    expect_exit(&out, 0, "settings import toml");
    assert!(
        stdout_text(&out).contains("imported settings"),
        "import output: {}",
        stdout_text(&out)
    );

    let json_path = h.dirs.root.join("settings-export.json");
    let json_arg = json_path.to_string_lossy().into_owned();
    let out = h.dirs.ctl_json(&["settings", "export", &json_arg]).await;
    expect_exit(&out, 0, "settings export json");
    let exported = parse_json(&out);
    assert_eq!(exported["format"], "json");
    let mut json_settings: Value =
        serde_json::from_str(&fs::read_to_string(&json_path).expect("read exported JSON"))
            .expect("parse exported JSON");
    assert_eq!(json_settings["socks_port"], 2090);
    json_settings["socks_port"] = Value::from(2091);
    fs::write(
        &json_path,
        serde_json::to_string_pretty(&json_settings).expect("encode edited JSON"),
    )
    .expect("write edited JSON");

    let out = h.dirs.ctl_json(&["settings", "import", &json_arg]).await;
    expect_exit(&out, 0, "settings import json");
    let imported = parse_json(&out);
    assert_eq!(imported["settings"]["socks_port"], 2091);
    assert!(imported["revision"].as_u64().unwrap_or(0) > 0);
    h.shutdown().await;
}

#[tokio::test]
async fn json_status_is_single_object() {
    let mut h = Harness::start(StartOptions::default()).await;
    let out = h.dirs.ctl_json(&["status"]).await;
    expect_exit(&out, 0, "status --json");
    let stdout = stdout_text(&out);
    assert_eq!(
        stdout.trim().lines().count(),
        1,
        "status --json must print one line: {stdout:?}"
    );
    let status = parse_json(&out);
    assert!(status.is_object(), "status --json must be an object");
    assert_eq!(status["pid"], h.pid());
    assert!(
        status["server_version"]
            .as_str()
            .is_some_and(|version| !version.is_empty())
    );
    assert_eq!(status["session"]["state"]["state"], "stopped");
    assert_eq!(status["recovery"]["state"], "clean");
    assert!(status["geodata"].is_object());

    let out = h.dirs.ctl(&["status"]).await;
    expect_exit(&out, 0, "status human");
    let human = stdout_text(&out);
    assert!(human.contains("daemon:"), "status: {human}");
    assert!(human.contains("session: stopped"), "status: {human}");
    assert!(human.contains("node: none"), "status: {human}");
    assert!(human.contains("recovery: clean"), "status: {human}");
    h.shutdown().await;
}

const DROP_NOTICE_PREFIX: &str = "notice: ";
const CLI_DROP_NOTICE_SUFFIX: &str = " backend log line(s) dropped";
const UPSTREAM_DROP_NOTICE_SUFFIX: &str = " backend log line(s) dropped before delivery under load";

fn parse_drop_notice(line: &str, suffix: &str) -> Option<u64> {
    let count = line
        .strip_prefix(DROP_NOTICE_PREFIX)?
        .strip_suffix(suffix)?;
    if count.is_empty() || !count.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    count.parse().ok()
}

fn human_drop_count(line: &str) -> Option<u64> {
    parse_drop_notice(line, CLI_DROP_NOTICE_SUFFIX)
        .or_else(|| parse_drop_notice(line, UPSTREAM_DROP_NOTICE_SUFFIX))
}

async fn assert_logs_follow(json: bool, signal: libc::c_int) {
    let mut h = Harness::start(StartOptions {
        burst_lines: BURST_LINES,
        log_level: "trace",
        antidpi_pending: false,
    })
    .await;
    let mut child = h.dirs.spawn_cli(json, &["logs", "--follow"]);
    let stdout = child.stdout.take().expect("cli stdout");
    let stderr = child.stderr.take().expect("cli stderr");
    let stderr_task = tokio::spawn(async move {
        let mut text = String::new();
        let mut reader = tokio::io::BufReader::new(stderr);
        reader
            .read_to_string(&mut text)
            .await
            .expect("read follow stderr");
        text
    });

    let log_path = h.dirs.paths.logs_dir().join("v2ray-rsd.log");
    wait_for_log_contains(
        &h.dirs,
        &log_path,
        "connection subscribe events=false logs=true",
    )
    .await;

    let out = h.dirs.ctl_json(&["connect"]).await;
    expect_exit(&out, 0, "connect for log burst");
    wait_for_file(
        &h.dirs,
        &h.backend_done_file,
        "fake backend burst completion",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let mut reader = tokio::io::BufReader::new(stdout).lines();
    let mut saw_line = false;
    let mut saw_generation = None;
    let mut dropped_total = 0u64;
    let drain = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let Some(line) = reader.next_line().await.expect("read follow stdout") else {
                panic!("logs --follow closed stdout before drop notice");
            };
            if line.is_empty() {
                continue;
            }
            if json {
                let value: Value = serde_json::from_str(&line)
                    .unwrap_or_else(|err| panic!("invalid NDJSON line {line:?}: {err}"));
                match value["type"].as_str() {
                    Some("line") => {
                        let text = value["line"].as_str().unwrap_or_else(|| {
                            panic!("NDJSON line entry missing string `line`: {line:?}")
                        });
                        if text.contains("fake-backend burst line") {
                            saw_line = true;
                            saw_generation = value["generation"].as_u64();
                        } else if let Some(count) =
                            parse_drop_notice(text, UPSTREAM_DROP_NOTICE_SUFFIX)
                        {
                            assert!(
                                count > 0,
                                "NDJSON upstream drop notice must carry a positive count: {line:?}"
                            );
                            dropped_total += count;
                        } else if text.starts_with(DROP_NOTICE_PREFIX) {
                            panic!("unexpected NDJSON notice line entry {line:?}");
                        }
                    }
                    Some("dropped") => {
                        let count = value["dropped"]
                            .as_u64()
                            .unwrap_or_else(|| panic!("invalid NDJSON dropped line {line:?}"));
                        assert!(
                            count > 0,
                            "NDJSON dropped notice must carry a positive count: {line:?}"
                        );
                        dropped_total += count;
                    }
                    _ => {}
                }
            } else {
                if line.contains("fake-backend burst line") {
                    saw_line = true;
                }
                if let Some(count) = human_drop_count(&line) {
                    assert!(
                        count > 0,
                        "human dropped notice must carry a positive count: {line:?}"
                    );
                    dropped_total += count;
                } else if line.starts_with(DROP_NOTICE_PREFIX) {
                    panic!("unexpected human notice line {line:?}");
                }
            }
            if saw_line && dropped_total > 0 {
                break;
            }
        }
    })
    .await;
    assert!(
        drain.is_ok(),
        "timed out observing burst lines and drops: saw_line={saw_line} dropped={dropped_total}\n{}",
        h.diagnostics()
    );
    assert!(
        saw_line,
        "logs --follow (json={json}) did not deliver backend burst lines\n{}",
        h.diagnostics()
    );
    assert!(
        dropped_total > 0,
        "logs --follow (json={json}) did not report a positive dropped count\n{}",
        h.diagnostics()
    );
    if json {
        assert_eq!(
            saw_generation,
            Some(1),
            "NDJSON generation mismatch\n{}",
            h.diagnostics()
        );
    }

    let pid = child.id().expect("follow cli pid");
    let rc = unsafe { libc::kill(pid as libc::pid_t, signal) };
    assert_eq!(
        rc,
        0,
        "signal follow cli {signal}: {}",
        std::io::Error::last_os_error()
    );
    let _remaining = tokio::time::timeout(Duration::from_secs(15), async {
        let mut rest = String::new();
        let mut inner = reader.into_inner();
        inner
            .read_to_string(&mut rest)
            .await
            .expect("drain remaining follow stdout");
        rest
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "logs --follow did not finish draining after signal\n{}",
            h.diagnostics()
        )
    });
    let status = tokio::time::timeout(TIMEOUT, child.wait())
        .await
        .unwrap_or_else(|_| panic!("wait logs --follow timed out\n{}", h.diagnostics()))
        .expect("wait logs --follow");
    assert_eq!(
        status.code(),
        Some(0),
        "logs --follow must exit 0 on signal {signal}\n{}",
        h.diagnostics()
    );
    let stderr = stderr_task.await.expect("join follow stderr reader");
    assert_stderr_clean(&stderr);
    assert!(
        stderr.is_empty(),
        "logs --follow stderr not empty: {stderr}\n{}",
        h.diagnostics()
    );
    let session_status = wait_for_session_state(&h.dirs, "running").await;
    assert_eq!(
        session_status["session"]["state"]["state"],
        "running",
        "session must keep running after follower exits: {session_status}\n{}",
        h.diagnostics()
    );
    h.shutdown().await;
}

#[tokio::test]
async fn logs_follow_reports_drops_and_exits_on_sigint() {
    for json in [false, true] {
        assert_logs_follow(json, libc::SIGINT).await;
    }
}

#[tokio::test]
async fn logs_follow_reports_drops_and_exits_on_sigterm() {
    for json in [false, true] {
        assert_logs_follow(json, libc::SIGTERM).await;
    }
}

#[tokio::test]
async fn logs_follow_reports_structured_dropped_field_from_peer() {
    let dirs = DirFixture::new();
    let listener = UnixListener::bind(&dirs.socket).expect("bind scripted log peer");
    let expected = ExpectedIdentity::from_paths(&dirs.paths);
    let hello = HelloResponse {
        server_version: "test".into(),
        protocol_version: PROTOCOL_VERSION,
        capabilities: vec!["events".into(), "logs".into()],
        runtime_mode: expected.runtime_mode,
        profile: expected.profile,
        directories: expected.directories,
        daemon_uid: unsafe { libc::geteuid() },
    };
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept scripted log peer");
        let (read_half, write_half) = stream.into_split();
        let mut reader = FrameReader::new(read_half);
        let mut writer = FrameWriter::new(write_half);

        let hello_request = read_request(&mut reader).await;
        assert_eq!(hello_request.method_name(), "hello");
        let response =
            Response::success(hello_request.id, Success::Hello(hello)).expect("hello response");
        writer
            .write_frame(&Frame::Response(response))
            .await
            .expect("write hello response");

        let subscribe_request = read_request(&mut reader).await;
        assert_eq!(subscribe_request.method_name(), "subscribe");
        let response = Response::success(
            subscribe_request.id,
            Success::Subscribe(SubscribeResult {
                events: false,
                logs: true,
            }),
        )
        .expect("subscribe response");
        writer
            .write_frame(&Frame::Response(response))
            .await
            .expect("write subscribe response");
        writer
            .write_frame(&Frame::Log(LogBatch::new(
                1,
                vec!["backend line one".into()],
                7,
            )))
            .await
            .expect("write log batch");
        if let Some(frame) = reader.read_frame().await.expect("read peer frame") {
            panic!("unexpected client frame after subscribe: {frame:?}");
        }
    });

    let mut child = dirs.spawn_cli(true, &["logs", "--follow"]);
    let stdout = child.stdout.take().expect("cli stdout");
    let stderr = child.stderr.take().expect("cli stderr");
    let stderr_task = tokio::spawn(async move {
        let mut text = String::new();
        tokio::io::BufReader::new(stderr)
            .read_to_string(&mut text)
            .await
            .expect("read follow stderr");
        text
    });

    let mut lines = tokio::io::BufReader::new(stdout).lines();
    let mut entries = Vec::with_capacity(2);
    for _ in 0..2 {
        let line = tokio::time::timeout(TIMEOUT, lines.next_line())
            .await
            .expect("timed out reading scripted follow output")
            .expect("read scripted follow stdout")
            .expect("scripted follow stdout closed early");
        let value: Value = serde_json::from_str(&line)
            .unwrap_or_else(|err| panic!("invalid NDJSON line {line:?}: {err}"));
        entries.push(value);
    }
    let dropped = entries
        .iter()
        .find(|entry| entry["type"].as_str() == Some("dropped"))
        .unwrap_or_else(|| panic!("missing dropped entry: {entries:?}"));
    assert_eq!(
        dropped,
        &serde_json::json!({ "type": "dropped", "dropped": 7 })
    );
    let line_entry = entries
        .iter()
        .find(|entry| entry["type"].as_str() == Some("line"))
        .unwrap_or_else(|| panic!("missing line entry: {entries:?}"));
    assert_eq!(
        line_entry,
        &serde_json::json!({
            "type": "line",
            "generation": 1,
            "line": "backend line one",
        })
    );

    let pid = child.id().expect("follow cli pid");
    let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGINT) };
    assert_eq!(
        rc,
        0,
        "signal follow cli SIGINT: {}",
        std::io::Error::last_os_error()
    );
    let status = tokio::time::timeout(TIMEOUT, child.wait())
        .await
        .expect("wait scripted logs --follow timed out")
        .expect("wait scripted logs --follow");
    assert_eq!(
        status.code(),
        Some(0),
        "scripted logs --follow must exit 0 on SIGINT"
    );
    let stderr = stderr_task.await.expect("join scripted follow stderr");
    assert_stderr_clean(&stderr);
    assert!(
        stderr.is_empty(),
        "scripted logs --follow stderr not empty: {stderr}"
    );
    timeout(TIMEOUT, server)
        .await
        .expect("scripted log peer timed out")
        .expect("scripted log peer task");
}

#[tokio::test]
async fn logs_tail_reads_daemon_log_file() {
    let mut h = Harness::start(StartOptions::default()).await;
    let log_path = h.dirs.paths.logs_dir().join("v2ray-rsd.log");
    wait_for_log_contains(&h.dirs, &log_path, "v2ray-rsd listening on").await;
    h.shutdown().await;

    let log_text = fs::read_to_string(&log_path).expect("read daemon log");
    let lines: Vec<&str> = log_text.lines().filter(|line| !line.is_empty()).collect();
    assert!(lines.len() >= 2, "daemon log too short: {log_text:?}");
    let tail = &lines[lines.len() - 2..];
    let expected = format!("{}\n", tail.join("\n"));

    let out = h.dirs.ctl(&["logs", "--tail", "2"]).await;
    expect_exit(&out, 0, "logs --tail human");
    assert_eq!(stdout_text(&out), expected);

    let out = h.dirs.ctl_json(&["logs", "--tail", "2"]).await;
    expect_exit(&out, 0, "logs --tail json");
    let entries = parse_json(&out);
    let entries = array(&entries, "logs --tail json");
    assert_eq!(entries.len(), 2);
    for (entry, expected_line) in entries.iter().zip(tail) {
        assert_eq!(entry["line"], *expected_line);
    }

    let offline = DirFixture::new();
    let out = offline.ctl(&["logs", "--tail", "5"]).await;
    expect_exit(&out, 0, "logs tail missing file");
    assert!(out.stdout.is_empty(), "missing log file must print nothing");
    let out = offline.ctl_json(&["logs", "--tail", "5"]).await;
    expect_exit(&out, 0, "logs tail missing file json");
    let entries = parse_json(&out);
    assert!(array(&entries, "empty logs json").is_empty());
}

#[tokio::test]
async fn logs_tail_rejects_symlink_and_oversize_log() {
    let dirs = DirFixture::new();
    let log_path = dirs.paths.logs_dir().join("v2ray-rsd.log");
    fs::create_dir_all(dirs.paths.logs_dir()).expect("create logs dir");
    let real = dirs.root.join("real.log");
    fs::write(&real, "first line\nsecond line\n").expect("write real log");
    std::os::unix::fs::symlink(&real, &log_path).expect("symlink log");
    for json in [false, true] {
        let out = if json {
            dirs.ctl_json(&["logs", "--tail", "2"]).await
        } else {
            dirs.ctl(&["logs", "--tail", "2"]).await
        };
        let stderr = expect_failure(&out, 1, "logs --tail symlink");
        assert!(
            stderr.contains("daemon log"),
            "unexpected symlink stderr: {stderr}"
        );
    }
    fs::remove_file(&log_path).expect("remove symlink");
    let max_bytes = 5 * 1024 * 1024 + 64 * 1024;
    let file = File::create(&log_path).expect("create oversize log");
    file.set_len(max_bytes + 1).expect("size oversize log");
    for json in [false, true] {
        let out = if json {
            dirs.ctl_json(&["logs", "--tail", "2"]).await
        } else {
            dirs.ctl(&["logs", "--tail", "2"]).await
        };
        let stderr = expect_failure(&out, 1, "logs --tail oversize");
        assert!(
            stderr.contains("exceeds"),
            "unexpected oversize stderr: {stderr}"
        );
    }
}

#[tokio::test]
async fn logs_follow_tail_prints_nothing_when_auth_fails() {
    for json in [false, true] {
        let dirs = DirFixture::new();
        let log_path = dirs.paths.logs_dir().join("v2ray-rsd.log");
        fs::create_dir_all(dirs.paths.logs_dir()).expect("create logs dir");
        fs::write(&log_path, "local line one\nlocal line two\n").expect("write local log");
        let listener = UnixListener::bind(&dirs.socket).expect("bind auth failure mock");
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept auth failure peer");
            let (read_half, write_half) = stream.into_split();
            let mut reader = FrameReader::new(read_half);
            let _request = read_request(&mut reader).await;
            drop(write_half);
        });
        let out = if json {
            dirs.ctl_json(&["logs", "--tail", "2", "--follow"]).await
        } else {
            dirs.ctl(&["logs", "--tail", "2", "--follow"]).await
        };
        let stderr = expect_failure(&out, 4, "logs --tail --follow auth failure");
        assert!(
            stderr.contains("daemon rejected authorization"),
            "unexpected auth stderr: {stderr}"
        );
        timeout(TIMEOUT, server)
            .await
            .expect("auth failure mock timed out")
            .expect("auth failure mock task");
    }
}

#[tokio::test]
async fn daemon_stop_removes_socket_and_pid_file() {
    let mut h = Harness::start(StartOptions::default()).await;
    let out = h.dirs.ctl_json(&["daemon", "stop"]).await;
    expect_exit(&out, 0, "daemon stop");
    let result = parse_json(&out);
    assert_eq!(result["accepted"], true);
    let status = h.wait_exit(TIMEOUT).await;
    assert_eq!(
        status.code(),
        Some(0),
        "daemon stop exit\n{}",
        h.diagnostics()
    );
    assert!(
        !h.dirs.socket.exists(),
        "socket must be removed after daemon stop: {}",
        h.dirs.socket.display()
    );
    assert!(
        !h.dirs.pid_file.exists(),
        "pid file must be removed after daemon stop: {}",
        h.dirs.pid_file.display()
    );
}

#[tokio::test]
async fn geodata_status_failed_probe_and_tun_recover() {
    let mut h = Harness::start(StartOptions {
        antidpi_pending: true,
        ..StartOptions::default()
    })
    .await;

    let out = h.dirs.ctl_json(&["status"]).await;
    expect_exit(&out, 0, "status with pending anti-DPI recovery");
    let status = parse_json(&out);
    assert_eq!(status["recovery"]["state"], "pending");
    assert_eq!(status["recovery"]["kind"], "anti_dpi");
    assert!(
        h.helper_log.exists(),
        "anti-DPI helper was not invoked at startup"
    );

    let out = h.dirs.ctl(&["status"]).await;
    expect_exit(&out, 0, "status human pending recovery");
    assert!(
        stdout_text(&out).contains("recovery: pending (anti_dpi)"),
        "unexpected status: {}",
        stdout_text(&out)
    );

    let out = h.dirs.ctl_json(&["geodata", "status"]).await;
    expect_exit(&out, 0, "geodata status");
    let geodata = parse_json(&out);
    assert!(geodata["geoip_present"].is_boolean(), "geodata: {geodata}");
    assert!(
        geodata["geosite_present"].is_boolean(),
        "geodata: {geodata}"
    );
    assert_eq!(geodata["updating"], false);

    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind closed probe port");
    let closed_port = listener.local_addr().expect("closed port addr").port();
    drop(listener);
    let uri = format!("vless://{CLOSED_UUID}@127.0.0.1:{closed_port}#closed");
    let out = h
        .dirs
        .ctl_json(&["node", "add", &uri, "--remark", "closed"])
        .await;
    expect_exit(&out, 0, "add closed-port node");

    let out = h.dirs.ctl(&["node", "ping", "closed"]).await;
    expect_exit(&out, 0, "node ping closed port");
    assert_eq!(stdout_text(&out).trim(), "timeout");

    let out = h.dirs.ctl_json(&["node", "ping", "closed"]).await;
    expect_exit(&out, 0, "node ping closed port json");
    let ping = parse_json(&out);
    assert_eq!(ping["name"], "closed");
    assert!(ping["latency_ms"].is_null(), "ping: {ping}");

    let out = h.dirs.ctl_json(&["node", "real-delay", "closed"]).await;
    let stderr = expect_failure(&out, 2, "real-delay disabled");
    assert!(
        stderr.contains("Real Delay is disabled"),
        "unexpected stderr: {stderr}"
    );

    let out = h.dirs.ctl(&["tun", "recover"]).await;
    expect_exit(&out, 0, "tun recover anti-DPI");
    assert!(
        stdout_text(&out).contains("recovery: clean"),
        "unexpected recover output: {}",
        stdout_text(&out)
    );
    assert!(
        !h.dirs.paths.state_dir().join("antidpi.v1.json").exists(),
        "anti-DPI journal must be removed after recovery"
    );
    assert!(h.antidpi_marker.exists(), "first helper call must fail");
    let helper_calls = fs::read_to_string(&h.helper_log).expect("read helper log");
    let remove_calls = helper_calls
        .lines()
        .filter(|line| line.contains("remove-rules"))
        .count();
    assert!(
        remove_calls >= 2,
        "expected startup and recovery helper calls: {helper_calls:?}"
    );

    let out = h.dirs.ctl_json(&["status"]).await;
    expect_exit(&out, 0, "status after recovery");
    let status = parse_json(&out);
    assert_eq!(status["recovery"]["state"], "clean");

    let out = h.dirs.ctl_json(&["tun", "recover"]).await;
    let stderr = expect_failure(&out, 1, "recover when clean");
    assert!(
        stderr.contains("no recovery is pending"),
        "unexpected stderr: {stderr}"
    );
    h.shutdown().await;
}
