use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt, symlink};
use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_v2ray-rsd");
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
const DAEMON_STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const JOURNAL_FILE: &str = "import-backup.v1.json";
const BACKUP_DIR: &str = "import-backup.v1";
const LOCK_FILE: &str = "v2ray-rs.lock";

const SOURCE_LOCK_MARKER: &[u8] = b"source-lock-fixture\n";
const SETTINGS_BYTES: &[u8] = b"version = 1\nsocks_port = 2080\nhttp_port = 2081\nauto_update_subscriptions = false\nsubscription_update_interval_secs = 86400\nauto_update_geodata = false\ngeodata_update_interval_secs = 604800\nlanguage = \"english\"\nminimize_to_tray = true\nnotifications_enabled = true\nonboarding_complete = false\n[backend]\nbackend_type = \"xray\"\n[dns]\nenabled = false\n";
const SUBSCRIPTIONS_BYTES: &[u8] = b"[]\n";
const CUSTOM_NODES_BYTES: &[u8] = b"[]\n";
const ROUTING_RULES_BYTES: &[u8] = b"{\"rules\":[]}\n";
const BLOB_A_BYTES: &[u8] = b"subscription blob alpha\n";
const BLOB_B_BYTES: &[u8] = b"\x00\x01\x02\xffblob-b\n";
const PRESET_BYTES: &[u8] = b"{\"name\":\"fixture\"}\n";
const LATENCY_BYTES: &[u8] = b"{\"samples\":[]}\n";
const ORIGINAL_SETTINGS_BYTES: &[u8] = b"version = 1\nsocks_port = 1080\nhttp_port = 1081\nauto_update_subscriptions = false\nsubscription_update_interval_secs = 86400\nauto_update_geodata = false\ngeodata_update_interval_secs = 604800\nlanguage = \"english\"\nminimize_to_tray = true\nnotifications_enabled = true\nonboarding_complete = false\n[backend]\nbackend_type = \"xray\"\n[dns]\nenabled = false\n";
const IMPORTED_SETTINGS_BYTES: &[u8] = b"not valid toml = [\n";
const IMPORTED_SUBSCRIPTIONS_BYTES: &[u8] = b"[]\n";
const IMPORTED_LATENCY_BYTES: &[u8] = b"{\"nodes\":{\"new\":1}}\n";
const ORIGINAL_LATENCY_BYTES: &[u8] = b"{\"nodes\":{\"old\":1}}\n";
const CONCURRENT_SETTINGS_BYTES: &[u8] = b"# edited concurrently after import\n";
const OLD_TARGET_SETTINGS: &[u8] = b"# old target settings\n";
const OLD_TARGET_SUBSCRIPTIONS: &[u8] = b"[]\n";

static NEXT_LOG: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, PartialEq, Eq)]
enum TreeEntry {
    Dir(u32),
    File { mode: u32, bytes: Vec<u8> },
    Symlink { target: PathBuf },
    Other(u32),
}

struct Sandbox {
    _tmp: TempDir,
    root: PathBuf,
    logs: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let root = tmp.path().to_path_buf();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("set temp root mode");
        let logs = root.join("logs");
        private_dir(&logs);
        Self {
            _tmp: tmp,
            root,
            logs,
        }
    }
}

struct SourceFixture {
    root: PathBuf,
    config_dir: PathBuf,
    data_dir: PathBuf,
    state_dir: PathBuf,
    runtime_dir: PathBuf,
    lock_path: PathBuf,
}

impl SourceFixture {
    fn new(root: PathBuf) -> Self {
        let config_dir = root.join("config");
        let data_dir = root.join("data");
        let state_dir = root.join("state");
        let runtime_dir = root.join("runtime");
        let lock_path = runtime_dir.join(LOCK_FILE);
        Self {
            root,
            config_dir,
            data_dir,
            state_dir,
            runtime_dir,
            lock_path,
        }
    }

    fn with_layout(
        root: PathBuf,
        config_dir: PathBuf,
        data_dir: PathBuf,
        state_dir: PathBuf,
        runtime_dir: PathBuf,
    ) -> Self {
        let lock_path = runtime_dir.join(LOCK_FILE);
        Self {
            root,
            config_dir,
            data_dir,
            state_dir,
            runtime_dir,
            lock_path,
        }
    }

    fn standard(root: PathBuf) -> Self {
        let source = Self::new(root);
        source.create_dirs();
        source.write_lock();
        source
    }

    fn create_dirs(&self) {
        for dir in [
            &self.config_dir,
            &self.data_dir,
            &self.state_dir,
            &self.runtime_dir,
        ] {
            private_dir(dir);
        }
    }

    fn write_lock(&self) {
        write_private_file(&self.lock_path, SOURCE_LOCK_MARKER);
    }
}

struct SystemWorkspace {
    root: PathBuf,
    env_root: PathBuf,
    config_dir: PathBuf,
    data_dir: PathBuf,
    cache_dir: PathBuf,
    runtime_dir: PathBuf,
    state_dir: PathBuf,
    socket: PathBuf,
    pid_file: PathBuf,
}

impl SystemWorkspace {
    fn new(root: PathBuf) -> Self {
        private_dir(&root);
        let env_root = root
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| root.clone());
        let socket_parent = root.join("run");
        private_dir(&socket_parent);
        let socket = socket_parent.join("v2ray-rsd.sock");
        let pid_file = root.join("v2ray-rsd.pid");
        Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            runtime_dir: root.join("runtime"),
            state_dir: root.join("state"),
            socket,
            pid_file,
            root,
            env_root,
        }
    }

    fn create_workspace_dirs(&self) {
        for dir in [
            self.config_dir.clone(),
            self.data_dir.clone(),
            self.cache_dir.clone(),
            self.runtime_dir.clone(),
            self.state_dir.clone(),
            self.data_dir.join("subscriptions"),
        ] {
            private_dir(&dir);
        }
    }

    fn base_command(&self) -> Command {
        let mut command = Command::new(BIN);
        command
            .arg("--config-dir")
            .arg(&self.config_dir)
            .arg("--data-dir")
            .arg(&self.data_dir)
            .arg("--cache-dir")
            .arg(&self.cache_dir)
            .arg("--runtime-dir")
            .arg(&self.runtime_dir)
            .arg("--state-dir")
            .arg(&self.state_dir)
            .arg("--socket")
            .arg(&self.socket)
            .env("HOME", &self.env_root)
            .env("XDG_CONFIG_HOME", self.env_root.join("xdg-config"))
            .env("XDG_DATA_HOME", self.env_root.join("xdg-data"))
            .env("XDG_CACHE_HOME", self.env_root.join("xdg-cache"))
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("XDG_STATE_HOME")
            .env_remove("V2RAY_RS_CONFIG_DIR")
            .env_remove("V2RAY_RS_DATA_DIR")
            .env_remove("V2RAY_RS_CACHE_DIR")
            .env_remove("V2RAY_RS_RUNTIME_DIR")
            .env_remove("V2RAY_RS_STATE_DIR")
            .env_remove("V2RAY_RS_SOCKET")
            .env_remove("V2RAY_RS_PROFILE")
            .env_remove("V2RAY_RS_DEV")
            .env_remove("V2RAY_RS_PEER_GROUP")
            .env_remove("V2RAY_RS_INSTALL_ICONS")
            .env_remove("V2RAYRS_ANTIDPI_STATE")
            .env_remove("NOTIFY_SOCKET");
        command
    }

    fn daemon_command(&self) -> Command {
        let mut command = self.base_command();
        command
            .arg("--system")
            .arg("--pid-file")
            .arg(&self.pid_file)
            .arg("--log-level")
            .arg("error");
        command
    }

    fn import_command(
        &self,
        source: &SourceFixture,
        source_runtime: Option<&Path>,
        force: bool,
    ) -> Command {
        let mut command = self.base_command();
        command
            .arg("import-user-data")
            .arg("--source-config")
            .arg(&source.config_dir)
            .arg("--source-data")
            .arg(&source.data_dir)
            .arg("--source-state")
            .arg(&source.state_dir);
        if let Some(runtime) = source_runtime {
            command.arg("--source-runtime").arg(runtime);
        }
        if force {
            command.arg("--force");
        }
        command
    }

    fn recover_command(&self) -> Command {
        let mut command = self.base_command();
        command.arg("import-user-data").arg("--recover");
        command
    }
}

struct HeldLock {
    _file: File,
}

impl HeldLock {
    fn exclusive(path: &Path) -> Self {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap_or_else(|err| panic!("open lock {}: {err}", path.display()));
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(
            rc,
            0,
            "flock {}: {}",
            path.display(),
            std::io::Error::last_os_error()
        );
        Self { _file: file }
    }
}

struct CommandResult {
    status: ExitStatus,
    stderr: String,
}

fn run_command(
    mut command: Command,
    logs_dir: &Path,
    label: &str,
    timeout: Duration,
) -> CommandResult {
    let serial = NEXT_LOG.fetch_add(1, Ordering::Relaxed);
    let stderr_path = logs_dir.join(format!("{label}-{serial}.stderr"));
    let stderr_file = File::create(&stderr_path)
        .unwrap_or_else(|err| panic!("create stderr log {}: {err}", stderr_path.display()));
    stderr_file
        .set_permissions(fs::Permissions::from_mode(0o600))
        .unwrap_or_else(|err| panic!("chmod stderr log {}: {err}", stderr_path.display()));
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file));

    let mut child = command
        .spawn()
        .unwrap_or_else(|err| panic!("spawn v2ray-rsd for {label}: {err}"));
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
                return CommandResult { status, stderr };
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
                    panic!("v2ray-rsd {label} timed out after {timeout:?}; stderr:\n{stderr}");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("wait for v2ray-rsd {label}: {err}");
            }
        }
    }
}

struct TracedChild {
    pid: libc::pid_t,
    reaped: bool,
}

impl TracedChild {
    fn new(pid: libc::pid_t) -> Self {
        Self { pid, reaped: false }
    }

    fn wait_stop(&mut self, deadline: Instant, label: &str) -> libc::c_int {
        loop {
            let mut status = 0;
            let rc = unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) };
            if rc == self.pid {
                if libc::WIFSTOPPED(status) {
                    return libc::WSTOPSIG(status);
                }
                self.reaped = true;
                if libc::WIFSIGNALED(status) {
                    panic!(
                        "traced {label} child was killed by signal {} before checkpoint",
                        libc::WTERMSIG(status)
                    );
                }
                let code = if libc::WIFEXITED(status) {
                    libc::WEXITSTATUS(status)
                } else {
                    -1
                };
                panic!("traced {label} child exited with {code} before checkpoint");
            }
            if rc == -1 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                self.reaped = true;
                panic!("waitpid for traced {label} child failed: {err}");
            }
            if Instant::now() >= deadline {
                panic!("timed out tracing {label} child before checkpoint");
            }
            std::thread::sleep(Duration::from_micros(250));
        }
    }

    fn kill_and_reap(&mut self, label: &str) {
        let rc = unsafe { libc::kill(self.pid, libc::SIGKILL) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            assert_eq!(
                err.raw_os_error(),
                Some(libc::ESRCH),
                "kill({}, SIGKILL) failed: {err}",
                self.pid
            );
        }
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        loop {
            let mut status = 0;
            let rc = unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) };
            if rc == self.pid {
                self.reaped = true;
                assert!(
                    libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGKILL,
                    "traced {label} child did not die from SIGKILL (status {status:#x})"
                );
                return;
            }
            if rc == -1 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                self.reaped = true;
                panic!("waitpid after SIGKILL for traced {label} child failed: {err}");
            }
            assert!(
                Instant::now() < deadline,
                "timed out reaping traced {label} child after SIGKILL"
            );
            std::thread::sleep(Duration::from_micros(250));
        }
    }
}

impl Drop for TracedChild {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        unsafe {
            libc::kill(self.pid, libc::SIGKILL);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut status = 0;
            let rc = unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) };
            if rc == self.pid {
                self.reaped = true;
                return;
            }
            if rc == -1 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                self.reaped = true;
                return;
            }
            if Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn settings_replacement_pending_checkpoint(
    settings_path: &Path,
    source_settings: &[u8],
    journal_path: &Path,
    settings_target: &str,
) -> bool {
    match fs::read(settings_path) {
        Ok(bytes) if bytes == source_settings => {}
        _ => return false,
    }
    let Ok(journal_bytes) = fs::read(journal_path) else {
        return false;
    };
    let Ok(document) = serde_json::from_slice::<Value>(&journal_bytes) else {
        return false;
    };
    let Some(entries) = document.get("entries").and_then(Value::as_array) else {
        return false;
    };
    let Some(entry) = entries
        .iter()
        .find(|entry| entry.get("target").and_then(Value::as_str) == Some(settings_target))
    else {
        return false;
    };
    entry.get("replaced").and_then(Value::as_bool) == Some(false)
}

fn run_import_traced_until_settings_replaced(
    mut command: Command,
    logs_dir: &Path,
    label: &str,
    settings_path: &Path,
    source_settings: &[u8],
    journal_path: &Path,
    timeout: Duration,
) {
    let serial = NEXT_LOG.fetch_add(1, Ordering::Relaxed);
    let stderr_path = logs_dir.join(format!("{label}-{serial}.stderr"));
    let stderr_file = File::create(&stderr_path)
        .unwrap_or_else(|err| panic!("create stderr log {}: {err}", stderr_path.display()));
    stderr_file
        .set_permissions(fs::Permissions::from_mode(0o600))
        .unwrap_or_else(|err| panic!("chmod stderr log {}: {err}", stderr_path.display()));
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file));
    unsafe {
        command.pre_exec(|| {
            let rc = libc::ptrace(
                libc::PTRACE_TRACEME,
                0 as libc::pid_t,
                std::ptr::null_mut::<libc::c_void>(),
                std::ptr::null_mut::<libc::c_void>(),
            );
            if rc == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    #[allow(clippy::zombie_processes)]
    let child = command
        .spawn()
        .unwrap_or_else(|err| panic!("spawn traced v2ray-rsd for {label}: {err}"));
    let pid = child.id() as libc::pid_t;
    let mut traced = TracedChild::new(pid);
    let deadline = Instant::now() + timeout;
    let initial_signal = traced.wait_stop(deadline, label);
    assert_eq!(
        initial_signal,
        libc::SIGTRAP,
        "expected initial exec trap for traced {label} child, got signal {initial_signal}"
    );
    let options =
        (libc::PTRACE_O_TRACESYSGOOD | libc::PTRACE_O_EXITKILL) as usize as *mut libc::c_void;
    let rc = unsafe {
        libc::ptrace(
            libc::PTRACE_SETOPTIONS,
            pid,
            std::ptr::null_mut::<libc::c_void>(),
            options,
        )
    };
    assert_eq!(
        rc,
        0,
        "ptrace(PTRACE_SETOPTIONS) failed for traced {label} child: {}",
        std::io::Error::last_os_error()
    );
    let settings_target = path_string(settings_path);
    let mut deliver: libc::c_int = 0;
    loop {
        let rc = unsafe {
            libc::ptrace(
                libc::PTRACE_SYSCALL,
                pid,
                std::ptr::null_mut::<libc::c_void>(),
                deliver as usize as *mut libc::c_void,
            )
        };
        assert_eq!(
            rc,
            0,
            "ptrace(PTRACE_SYSCALL) failed for traced {label} child: {}",
            std::io::Error::last_os_error()
        );
        deliver = 0;
        let signal = traced.wait_stop(deadline, label);
        if signal == (libc::SIGTRAP | 0x80) {
            if settings_replacement_pending_checkpoint(
                settings_path,
                source_settings,
                journal_path,
                &settings_target,
            ) {
                traced.kill_and_reap(label);
                return;
            }
            continue;
        }
        if signal == libc::SIGTRAP || signal == libc::SIGSTOP {
            continue;
        }
        deliver = signal;
    }
}

struct LiveDaemon {
    label: String,
    stderr_path: PathBuf,
    child: Option<Child>,
}

impl LiveDaemon {
    fn pid(&self) -> u32 {
        self.child.as_ref().expect("daemon child alive").id()
    }

    fn stderr(&self) -> String {
        fs::read_to_string(&self.stderr_path).unwrap_or_default()
    }

    fn poll_exit(&mut self) -> std::io::Result<Option<ExitStatus>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(None);
        };
        let status = child.try_wait()?;
        if status.is_some() {
            self.child = None;
        }
        Ok(status)
    }

    fn terminate(&mut self) -> ExitStatus {
        let pid = self.pid();
        let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        assert_eq!(
            rc,
            0,
            "kill({pid}, SIGTERM) failed: {}",
            std::io::Error::last_os_error()
        );
        self.wait_exit(COMMAND_TIMEOUT)
    }

    fn wait_exit(&mut self, timeout: Duration) -> ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            match self.poll_exit() {
                Ok(Some(status)) => return status,
                Ok(None) => {}
                Err(err) => {
                    if let Some(mut child) = self.child.take() {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                    panic!(
                        "wait for v2ray-rsd {}: {err}; stderr:\n{}",
                        self.label,
                        self.stderr()
                    );
                }
            }
            if Instant::now() >= deadline {
                if let Some(mut child) = self.child.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                panic!(
                    "v2ray-rsd {} timed out after {timeout:?}; stderr:\n{}",
                    self.label,
                    self.stderr()
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for LiveDaemon {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn spawn_live_daemon(
    mut command: Command,
    logs_dir: &Path,
    label: &str,
    notify_path: &Path,
) -> LiveDaemon {
    let serial = NEXT_LOG.fetch_add(1, Ordering::Relaxed);
    let stderr_path = logs_dir.join(format!("{label}-{serial}.stderr"));
    let stderr_file = File::create(&stderr_path)
        .unwrap_or_else(|err| panic!("create stderr log {}: {err}", stderr_path.display()));
    stderr_file
        .set_permissions(fs::Permissions::from_mode(0o600))
        .unwrap_or_else(|err| panic!("chmod stderr log {}: {err}", stderr_path.display()));
    command
        .env("NOTIFY_SOCKET", notify_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file));
    let child = command
        .spawn()
        .unwrap_or_else(|err| panic!("spawn v2ray-rsd for {label}: {err}"));
    LiveDaemon {
        label: label.to_string(),
        stderr_path,
        child: Some(child),
    }
}

fn wait_for_ready(notify: &UnixDatagram, daemon: &mut LiveDaemon, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    let mut buf = [0u8; 128];
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            panic!(
                "timed out waiting for READY=1; stderr:\n{}",
                daemon.stderr()
            );
        };
        notify
            .set_read_timeout(Some(remaining.min(Duration::from_millis(100))))
            .expect("set notify read timeout");
        match notify.recv(&mut buf) {
            Ok(n) if &buf[..n] == b"READY=1" => return,
            Ok(n) => panic!(
                "unexpected readiness notification {:?}; stderr:\n{}",
                String::from_utf8_lossy(&buf[..n]),
                daemon.stderr()
            ),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                let status = daemon
                    .poll_exit()
                    .unwrap_or_else(|err| panic!("wait for daemon child: {err}"));
                if let Some(status) = status {
                    panic!(
                        "daemon exited with {status} before READY=1; stderr:\n{}",
                        daemon.stderr()
                    );
                }
            }
            Err(err) => panic!("notify recv failed: {err}; stderr:\n{}", daemon.stderr()),
        }
    }
}

fn assert_exit(result: &CommandResult, expected: i32, label: &str) {
    assert_eq!(
        result.status.code(),
        Some(expected),
        "{label}: unexpected exit status; stderr:\n{}",
        result.stderr
    );
}

fn private_dir(path: &Path) {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .unwrap_or_else(|err| panic!("create private dir {}: {err}", path.display()));
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .unwrap_or_else(|err| panic!("set private dir mode {}: {err}", path.display()));
}

fn write_private_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        private_dir(parent);
    }
    fs::write(path, bytes).unwrap_or_else(|err| panic!("write {}: {err}", path.display()));
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .unwrap_or_else(|err| panic!("set file mode {}: {err}", path.display()));
}

fn assert_file_bytes(path: &Path, expected: &[u8]) {
    let actual = fs::read(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    assert_eq!(
        actual.as_slice(),
        expected,
        "unexpected bytes in {}",
        path.display()
    );
}

fn assert_mode(path: &Path, expected: u32) {
    let meta = fs::symlink_metadata(path)
        .unwrap_or_else(|err| panic!("metadata {}: {err}", path.display()));
    let mode = meta.permissions().mode() & 0o777;
    assert_eq!(
        mode,
        expected,
        "unexpected mode for {}: {mode:o}",
        path.display()
    );
}

fn assert_absent(path: &Path) {
    assert!(
        fs::symlink_metadata(path).is_err(),
        "expected path to be absent: {}",
        path.display()
    );
}

fn collect_tree(path: &Path, root: &Path, out: &mut BTreeMap<PathBuf, TreeEntry>) {
    let meta = fs::symlink_metadata(path)
        .unwrap_or_else(|err| panic!("metadata {}: {err}", path.display()));
    let rel = path
        .strip_prefix(root)
        .expect("path under root")
        .to_path_buf();
    let mode = meta.permissions().mode() & 0o777;
    if meta.file_type().is_symlink() {
        let target =
            fs::read_link(path).unwrap_or_else(|err| panic!("readlink {}: {err}", path.display()));
        out.insert(rel, TreeEntry::Symlink { target });
    } else if meta.file_type().is_dir() {
        out.insert(rel, TreeEntry::Dir(mode));
        let mut children = fs::read_dir(path)
            .unwrap_or_else(|err| panic!("read_dir {}: {err}", path.display()))
            .map(|entry| entry.expect("directory entry").path())
            .collect::<Vec<_>>();
        children.sort();
        for child in children {
            collect_tree(&child, root, out);
        }
    } else if meta.file_type().is_file() {
        let bytes = fs::read(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
        out.insert(rel, TreeEntry::File { mode, bytes });
    } else {
        out.insert(rel, TreeEntry::Other(mode));
    }
}

fn snapshot_tree(root: &Path) -> BTreeMap<PathBuf, TreeEntry> {
    let mut out = BTreeMap::new();
    if fs::symlink_metadata(root).is_ok() {
        collect_tree(root, root, &mut out);
    }
    out
}

fn populate_recognized_source(source: &SourceFixture) {
    write_private_file(&source.config_dir.join("settings.toml"), SETTINGS_BYTES);
    write_private_file(
        &source.data_dir.join("subscriptions.json"),
        SUBSCRIPTIONS_BYTES,
    );
    write_private_file(
        &source.data_dir.join("custom_nodes.json"),
        CUSTOM_NODES_BYTES,
    );
    write_private_file(
        &source.data_dir.join("routing_rules.json"),
        ROUTING_RULES_BYTES,
    );
    write_private_file(
        &source.data_dir.join("subscriptions/blob-a.txt"),
        BLOB_A_BYTES,
    );
    write_private_file(
        &source.data_dir.join("subscriptions/blob-b.bin"),
        BLOB_B_BYTES,
    );
    write_private_file(&source.data_dir.join("presets/fixture.json"), PRESET_BYTES);
    write_private_file(
        &source.state_dir.join("latency_snapshot.json"),
        LATENCY_BYTES,
    );
}

fn populate_source_exclusions(source: &SourceFixture) {
    write_private_file(&source.config_dir.join("extra.toml"), b"excluded config\n");
    write_private_file(&source.data_dir.join("extra.json"), b"excluded data\n");
    write_private_file(
        &source.data_dir.join("latency_snapshot.json"),
        b"legacy latency outside state\n",
    );
    write_private_file(
        &source.state_dir.join("instance.json"),
        b"excluded instance stamp\n",
    );
    write_private_file(
        &source.state_dir.join("tun_session.v1.json"),
        b"excluded tun journal\n",
    );
    write_private_file(
        &source.state_dir.join("antidpi.v1.json"),
        b"excluded antidpi journal\n",
    );
    write_private_file(
        &source.state_dir.join(JOURNAL_FILE),
        b"{\"version\":1,\"entries\":[]}\n",
    );
    write_private_file(
        &source.state_dir.join("logs/v2ray-rs.log"),
        b"excluded log\n",
    );
    write_private_file(&source.runtime_dir.join("backend.pid"), b"12345\n");
    write_private_file(
        &source.runtime_dir.join("generated/xray.json"),
        b"excluded generated config\n",
    );
}

fn assert_recognized_target(target: &SystemWorkspace) {
    let files = [
        (target.config_dir.join("settings.toml"), SETTINGS_BYTES),
        (
            target.data_dir.join("subscriptions.json"),
            SUBSCRIPTIONS_BYTES,
        ),
        (
            target.data_dir.join("custom_nodes.json"),
            CUSTOM_NODES_BYTES,
        ),
        (
            target.data_dir.join("routing_rules.json"),
            ROUTING_RULES_BYTES,
        ),
        (
            target.data_dir.join("subscriptions/blob-a.txt"),
            BLOB_A_BYTES,
        ),
        (
            target.data_dir.join("subscriptions/blob-b.bin"),
            BLOB_B_BYTES,
        ),
        (target.data_dir.join("presets/fixture.json"), PRESET_BYTES),
        (
            target.state_dir.join("latency_snapshot.json"),
            LATENCY_BYTES,
        ),
    ];
    for (path, expected) in files {
        assert_file_bytes(&path, expected);
        assert_mode(&path, 0o600);
    }

    for dir in [
        target.config_dir.clone(),
        target.data_dir.clone(),
        target.state_dir.clone(),
        target.runtime_dir.clone(),
        target.data_dir.join("subscriptions"),
        target.data_dir.join("presets"),
    ] {
        assert_mode(&dir, 0o700);
    }

    for excluded in [
        target.config_dir.join("extra.toml"),
        target.data_dir.join("extra.json"),
        target.data_dir.join("latency_snapshot.json"),
        target.state_dir.join("instance.json"),
        target.state_dir.join("tun_session.v1.json"),
        target.state_dir.join("antidpi.v1.json"),
        target.state_dir.join(JOURNAL_FILE),
        target.state_dir.join(BACKUP_DIR),
        target.state_dir.join("logs"),
        target.runtime_dir.join("backend.pid"),
        target.runtime_dir.join("generated"),
    ] {
        assert_absent(&excluded);
    }

    let target_lock = target.runtime_dir.join(LOCK_FILE);
    if let Ok(bytes) = fs::read(&target_lock) {
        assert_ne!(
            bytes, SOURCE_LOCK_MARKER,
            "source instance lock content must not be imported"
        );
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in digest.as_slice() {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn path_string(path: &Path) -> String {
    path.to_str()
        .expect("fixture paths must be UTF-8")
        .to_string()
}

fn write_journal(state_dir: &Path, entries: Vec<Value>) {
    private_dir(&state_dir.join(BACKUP_DIR));
    let document = json!({
        "version": 1,
        "entries": entries,
    });
    let bytes = serde_json::to_vec_pretty(&document).expect("serialize import journal");
    write_private_file(&state_dir.join(JOURNAL_FILE), &bytes);
}

fn restore_entry(
    state_dir: &Path,
    target_path: &Path,
    imported_bytes: &[u8],
    backup_name: &str,
    original_bytes: &[u8],
    backup_file_bytes: &[u8],
    original_mode: u32,
) -> (Value, PathBuf) {
    assert!(target_path.is_absolute(), "journal target must be absolute");
    let backup_dir = state_dir.join(BACKUP_DIR);
    let backup_path = backup_dir.join(backup_name);
    assert_eq!(backup_path.parent(), Some(backup_dir.as_path()));
    write_private_file(&backup_path, backup_file_bytes);
    let meta = fs::metadata(target_path)
        .unwrap_or_else(|err| panic!("metadata {}: {err}", target_path.display()));
    let entry = json!({
        "target": path_string(target_path),
        "sha256": sha256_hex(imported_bytes),
        "backup_path": path_string(&backup_path),
        "backup_sha256": sha256_hex(original_bytes),
        "original_mode": original_mode,
        "original_uid": meta.uid(),
        "original_gid": meta.gid(),
        "replaced": false,
    });
    (entry, backup_path)
}

fn remove_entry(target_path: &Path, imported_bytes: &[u8]) -> Value {
    assert!(target_path.is_absolute(), "journal target must be absolute");
    json!({
        "target": path_string(target_path),
        "sha256": sha256_hex(imported_bytes),
        "backup_path": Value::Null,
        "backup_sha256": Value::Null,
        "original_mode": Value::Null,
        "original_uid": Value::Null,
        "original_gid": Value::Null,
        "replaced": false,
    })
}

#[test]
fn clean_import_copies_recognized_files_and_excludes_other_files() {
    let sandbox = Sandbox::new();
    let source = SourceFixture::standard(sandbox.root.join("source"));
    populate_recognized_source(&source);
    populate_source_exclusions(&source);
    let target = SystemWorkspace::new(sandbox.root.join("target"));

    let source_before = snapshot_tree(&source.root);
    let command = target.import_command(&source, Some(&source.runtime_dir), false);
    let result = run_command(command, &sandbox.logs, "clean-import", COMMAND_TIMEOUT);

    assert_exit(&result, 0, "clean import");
    assert_eq!(
        snapshot_tree(&source.root),
        source_before,
        "clean import must leave source files and paths unchanged"
    );
    assert_recognized_target(&target);
}

#[test]
fn nonempty_target_refused_then_forced_replacement_copies_source() {
    let sandbox = Sandbox::new();
    let source = SourceFixture::standard(sandbox.root.join("source"));
    populate_recognized_source(&source);
    let target = SystemWorkspace::new(sandbox.root.join("target"));
    private_dir(&target.config_dir);
    private_dir(&target.data_dir);
    write_private_file(
        &target.config_dir.join("settings.toml"),
        OLD_TARGET_SETTINGS,
    );
    write_private_file(
        &target.data_dir.join("subscriptions.json"),
        OLD_TARGET_SUBSCRIPTIONS,
    );

    let source_before = snapshot_tree(&source.root);
    let target_before = snapshot_tree(&target.root);
    let refused_command = target.import_command(&source, Some(&source.runtime_dir), false);
    let refused = run_command(
        refused_command,
        &sandbox.logs,
        "nonempty-refusal",
        COMMAND_TIMEOUT,
    );

    assert_exit(&refused, 2, "non-empty target refusal");
    assert!(
        refused.stderr.contains("not empty"),
        "expected non-empty refusal, got: {}",
        refused.stderr
    );
    assert_eq!(
        snapshot_tree(&source.root),
        source_before,
        "refused import must leave source unchanged"
    );
    assert_eq!(
        snapshot_tree(&target.root),
        target_before,
        "refused import must leave target unchanged"
    );

    let forced_command = target.import_command(&source, Some(&source.runtime_dir), true);
    let forced = run_command(
        forced_command,
        &sandbox.logs,
        "forced-import",
        COMMAND_TIMEOUT,
    );
    assert_exit(&forced, 0, "forced replacement");
    assert_eq!(
        snapshot_tree(&source.root),
        source_before,
        "forced import must leave source unchanged"
    );
    assert_recognized_target(&target);
}

#[test]
fn rejects_symlinked_source_file() {
    let sandbox = Sandbox::new();
    let source = SourceFixture::new(sandbox.root.join("source"));
    source.create_dirs();
    source.write_lock();
    let outside = sandbox.root.join("outside-settings.toml");
    write_private_file(&outside, b"outside source settings\n");
    symlink(&outside, source.config_dir.join("settings.toml"))
        .expect("create source settings symlink");
    let target = SystemWorkspace::new(sandbox.root.join("target"));

    let source_before = snapshot_tree(&source.root);
    let target_before = snapshot_tree(&target.root);
    let command = target.import_command(&source, Some(&source.runtime_dir), true);
    let result = run_command(
        command,
        &sandbox.logs,
        "source-file-symlink",
        COMMAND_TIMEOUT,
    );

    assert_exit(&result, 2, "symlinked source file");
    assert!(
        result.stderr.contains("symlink"),
        "expected symlink refusal, got: {}",
        result.stderr
    );
    assert_eq!(snapshot_tree(&source.root), source_before);
    assert_eq!(snapshot_tree(&target.root), target_before);
    assert_file_bytes(&outside, b"outside source settings\n");
}

#[test]
fn rejects_symlinked_source_directory_component() {
    let sandbox = Sandbox::new();
    let source = SourceFixture::new(sandbox.root.join("source"));
    source.create_dirs();
    source.write_lock();
    let outside_dir = sandbox.root.join("outside-subscriptions");
    private_dir(&outside_dir);
    write_private_file(&outside_dir.join("blob.txt"), b"outside blob\n");
    symlink(&outside_dir, source.data_dir.join("subscriptions"))
        .expect("create source subscriptions symlink");
    let target = SystemWorkspace::new(sandbox.root.join("target"));

    let source_before = snapshot_tree(&source.root);
    let target_before = snapshot_tree(&target.root);
    let command = target.import_command(&source, Some(&source.runtime_dir), true);
    let result = run_command(
        command,
        &sandbox.logs,
        "source-dir-symlink",
        COMMAND_TIMEOUT,
    );

    assert_exit(&result, 2, "symlinked source directory component");
    assert!(
        result.stderr.contains("symlink"),
        "expected symlink refusal, got: {}",
        result.stderr
    );
    assert_eq!(snapshot_tree(&source.root), source_before);
    assert_eq!(snapshot_tree(&target.root), target_before);
    assert_file_bytes(&outside_dir.join("blob.txt"), b"outside blob\n");
}

#[test]
fn rejects_symlinked_target_with_force() {
    let sandbox = Sandbox::new();
    let source = SourceFixture::standard(sandbox.root.join("source"));
    populate_recognized_source(&source);
    let target = SystemWorkspace::new(sandbox.root.join("target"));
    private_dir(&target.config_dir);
    let outside = target.root.join("outside-target-settings.toml");
    write_private_file(&outside, b"outside target settings\n");
    symlink(&outside, target.config_dir.join("settings.toml"))
        .expect("create target settings symlink");

    let source_before = snapshot_tree(&source.root);
    let target_before = snapshot_tree(&target.root);
    let command = target.import_command(&source, Some(&source.runtime_dir), true);
    let result = run_command(command, &sandbox.logs, "target-symlink", COMMAND_TIMEOUT);

    assert_exit(&result, 2, "symlinked target with force");
    assert!(
        !result.stderr.is_empty(),
        "expected refusal diagnostic from daemon"
    );
    assert_eq!(snapshot_tree(&source.root), source_before);
    assert_eq!(snapshot_tree(&target.root), target_before);
    assert_file_bytes(&outside, b"outside target settings\n");
}

#[test]
fn rejects_held_source_lock() {
    let sandbox = Sandbox::new();
    let source = SourceFixture::standard(sandbox.root.join("source"));
    populate_recognized_source(&source);
    let target = SystemWorkspace::new(sandbox.root.join("target"));

    let source_before = snapshot_tree(&source.root);
    let target_before = snapshot_tree(&target.root);
    let held = HeldLock::exclusive(&source.lock_path);
    let command = target.import_command(&source, Some(&source.runtime_dir), true);
    let result = run_command(command, &sandbox.logs, "held-source-lock", COMMAND_TIMEOUT);

    assert_exit(&result, 2, "held source lock");
    assert!(
        result.stderr.contains("active") || result.stderr.contains("locked"),
        "expected active-source refusal, got: {}",
        result.stderr
    );
    assert_eq!(snapshot_tree(&source.root), source_before);
    assert_eq!(snapshot_tree(&target.root), target_before);
    drop(held);
}

#[test]
fn rejects_missing_source_lock() {
    let sandbox = Sandbox::new();
    let source = SourceFixture::new(sandbox.root.join("source"));
    source.create_dirs();
    populate_recognized_source(&source);
    let target = SystemWorkspace::new(sandbox.root.join("target"));

    let source_before = snapshot_tree(&source.root);
    let target_before = snapshot_tree(&target.root);
    let command = target.import_command(&source, Some(&source.runtime_dir), false);
    let result = run_command(
        command,
        &sandbox.logs,
        "missing-source-lock",
        COMMAND_TIMEOUT,
    );

    assert_exit(&result, 2, "missing source lock");
    assert!(
        result.stderr.contains("missing"),
        "expected missing-lock refusal, got: {}",
        result.stderr
    );
    assert_eq!(snapshot_tree(&source.root), source_before);
    assert_eq!(snapshot_tree(&target.root), target_before);
}

#[test]
fn rejects_active_target_lock() {
    let sandbox = Sandbox::new();
    let source = SourceFixture::standard(sandbox.root.join("source"));
    populate_recognized_source(&source);
    let target = SystemWorkspace::new(sandbox.root.join("target"));
    private_dir(&target.runtime_dir);
    let target_lock_path = target.runtime_dir.join(LOCK_FILE);
    write_private_file(&target_lock_path, b"target-lock-fixture\n");

    let source_before = snapshot_tree(&source.root);
    let target_before = snapshot_tree(&target.root);
    let held = HeldLock::exclusive(&target_lock_path);
    let command = target.import_command(&source, Some(&source.runtime_dir), true);
    let result = run_command(command, &sandbox.logs, "active-target", COMMAND_TIMEOUT);

    assert_exit(&result, 2, "active target lock");
    assert!(
        result.stderr.contains("active") || result.stderr.contains("locked"),
        "expected active-target refusal, got: {}",
        result.stderr
    );
    assert_eq!(snapshot_tree(&source.root), source_before);
    assert_eq!(snapshot_tree(&target.root), target_before);
    drop(held);
}

#[test]
fn rejects_overlapping_target_root() {
    let sandbox = Sandbox::new();
    let source = SourceFixture::standard(sandbox.root.join("source"));
    populate_recognized_source(&source);
    let mut target = SystemWorkspace::new(sandbox.root.join("target"));
    target.config_dir = source.config_dir.clone();

    let source_before = snapshot_tree(&source.root);
    let target_before = snapshot_tree(&target.root);
    let command = target.import_command(&source, Some(&source.runtime_dir), false);
    let result = run_command(command, &sandbox.logs, "target-overlap", COMMAND_TIMEOUT);

    assert_exit(&result, 2, "overlapping target root");
    assert!(
        result.stderr.contains("overlap"),
        "expected overlap refusal, got: {}",
        result.stderr
    );
    assert_eq!(snapshot_tree(&source.root), source_before);
    assert_eq!(snapshot_tree(&target.root), target_before);
}

#[test]
fn rejects_noncanonical_nested_source_roots() {
    let sandbox = Sandbox::new();
    let base = sandbox.root.join("nested-source");
    let config_dir = base.join("config");
    let data_dir = base.join("data");
    let state_dir = data_dir.join("inner/state");
    let runtime_dir = data_dir.join("inner/runtime");
    let source = SourceFixture::with_layout(base, config_dir, data_dir, state_dir, runtime_dir);
    source.create_dirs();
    source.write_lock();
    populate_recognized_source(&source);
    let target = SystemWorkspace::new(sandbox.root.join("target"));

    let source_before = snapshot_tree(&source.root);
    let target_before = snapshot_tree(&target.root);
    let command = target.import_command(&source, Some(&source.runtime_dir), false);
    let result = run_command(command, &sandbox.logs, "nested-source", COMMAND_TIMEOUT);

    assert_exit(&result, 2, "non-canonical nested source roots");
    assert!(
        result.stderr.contains("overlap"),
        "expected overlap refusal, got: {}",
        result.stderr
    );
    assert_eq!(snapshot_tree(&source.root), source_before);
    assert_eq!(snapshot_tree(&target.root), target_before);
}

#[test]
fn accepts_xdg_fallback_source_roots_without_source_runtime() {
    let sandbox = Sandbox::new();
    let xdg = sandbox.root.join("xdg");
    let config_dir = xdg.join("config/v2ray-rs");
    let data_dir = xdg.join("data/v2ray-rs");
    let state_dir = data_dir.join("state");
    let runtime_dir = data_dir.join("runtime");
    let source =
        SourceFixture::with_layout(xdg.clone(), config_dir, data_dir, state_dir, runtime_dir);
    source.create_dirs();
    source.write_lock();
    populate_recognized_source(&source);
    populate_source_exclusions(&source);
    let target = SystemWorkspace::new(sandbox.root.join("target"));

    let source_before = snapshot_tree(&source.root);
    let mut command = target.import_command(&source, None, false);
    command
        .env("XDG_CONFIG_HOME", xdg.join("config"))
        .env("XDG_DATA_HOME", xdg.join("data"))
        .env("XDG_CACHE_HOME", xdg.join("cache"))
        .env_remove("XDG_RUNTIME_DIR")
        .env_remove("XDG_STATE_HOME");
    let result = run_command(command, &sandbox.logs, "xdg-fallback", COMMAND_TIMEOUT);

    assert_exit(&result, 0, "XDG fallback source import");
    assert_eq!(
        snapshot_tree(&source.root),
        source_before,
        "XDG fallback import must leave source files and paths unchanged"
    );
    assert_recognized_target(&target);
}

#[test]
fn interrupted_import_blocks_startup_until_recovery_restores_and_removes() {
    let sandbox = Sandbox::new();
    let target = SystemWorkspace::new(sandbox.root.join("target"));
    target.create_workspace_dirs();
    let settings_path = target.config_dir.join("settings.toml");
    let subscriptions_path = target.data_dir.join("subscriptions.json");
    write_private_file(&settings_path, IMPORTED_SETTINGS_BYTES);
    write_private_file(&subscriptions_path, IMPORTED_SUBSCRIPTIONS_BYTES);
    let legacy_latency_path = target.data_dir.join("latency_snapshot.json");
    let state_latency_path = target.state_dir.join("latency_snapshot.json");
    write_private_file(&legacy_latency_path, LATENCY_BYTES);

    let (restore, backup_path) = restore_entry(
        &target.state_dir,
        &settings_path,
        IMPORTED_SETTINGS_BYTES,
        "fixture-restore.bak",
        ORIGINAL_SETTINGS_BYTES,
        ORIGINAL_SETTINGS_BYTES,
        0o600,
    );
    let remove = remove_entry(&subscriptions_path, IMPORTED_SUBSCRIPTIONS_BYTES);
    write_journal(&target.state_dir, vec![restore, remove]);
    let journal_path = target.state_dir.join(JOURNAL_FILE);
    let journal_before = fs::read(&journal_path).expect("read journal");
    let backup_before = fs::read(&backup_path).expect("read backup");
    let settings_before = fs::read(&settings_path).expect("read imported settings");
    let subscriptions_before = fs::read(&subscriptions_path).expect("read imported subscriptions");

    let notify_path = sandbox.logs.join("notify.sock");
    let notify = UnixDatagram::bind(&notify_path).expect("bind notify socket");
    notify
        .set_nonblocking(true)
        .expect("set notify socket nonblocking");
    let mut command = target.daemon_command();
    command.env("NOTIFY_SOCKET", &notify_path);
    let startup = run_command(
        command,
        &sandbox.logs,
        "daemon-startup-blocked",
        DAEMON_STARTUP_TIMEOUT,
    );

    assert_exit(&startup, 1, "daemon startup with pending import");
    assert!(
        startup.stderr.contains("import recovery is pending"),
        "expected import recovery gate diagnostic, got: {}",
        startup.stderr
    );
    assert!(
        !startup.stderr.contains("load settings"),
        "daemon must not open or warm the workspace before gating: {}",
        startup.stderr
    );
    assert_absent(&target.socket);
    assert_absent(&target.pid_file);
    let mut datagram = [0u8; 64];
    match notify.recv(&mut datagram) {
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("daemon reported readiness while import recovery was pending: {other:?}"),
    }
    assert_file_bytes(&settings_path, &settings_before);
    assert_file_bytes(&subscriptions_path, &subscriptions_before);
    assert_file_bytes(&journal_path, &journal_before);
    assert_file_bytes(&backup_path, &backup_before);
    assert_file_bytes(&legacy_latency_path, LATENCY_BYTES);
    assert_absent(&state_latency_path);

    let recover = run_command(
        target.recover_command(),
        &sandbox.logs,
        "recover-interrupted",
        COMMAND_TIMEOUT,
    );
    assert_exit(&recover, 0, "interrupted import recovery");
    assert_file_bytes(&settings_path, ORIGINAL_SETTINGS_BYTES);
    assert_mode(&settings_path, 0o600);
    assert_absent(&subscriptions_path);
    assert_absent(&journal_path);
    assert_absent(&backup_path);
    assert_file_bytes(&legacy_latency_path, LATENCY_BYTES);
    assert_absent(&state_latency_path);

    let live_notify_path = sandbox.logs.join("notify-live.sock");
    let live_notify = UnixDatagram::bind(&live_notify_path).expect("bind live notify socket");
    let live_command = target.daemon_command();
    let mut daemon = spawn_live_daemon(
        live_command,
        &sandbox.logs,
        "daemon-live",
        &live_notify_path,
    );
    wait_for_ready(&live_notify, &mut daemon, DAEMON_STARTUP_TIMEOUT);
    let socket_meta =
        fs::symlink_metadata(&target.socket).expect("read live daemon socket metadata");
    assert!(
        socket_meta.file_type().is_socket(),
        "expected unix socket at {}",
        target.socket.display()
    );
    let pid_text = fs::read_to_string(&target.pid_file)
        .unwrap_or_else(|err| panic!("read pid file {}: {err}", target.pid_file.display()));
    assert_eq!(
        pid_text,
        format!("{}\n", daemon.pid()),
        "unexpected pid file content in {}",
        target.pid_file.display()
    );
    assert_mode(&target.pid_file, 0o600);

    let status = daemon.terminate();
    assert_eq!(
        status.code(),
        Some(0),
        "live daemon SIGTERM exit; stderr:\n{}",
        daemon.stderr()
    );
    assert_absent(&target.socket);
    assert_absent(&target.pid_file);
}

#[test]
#[ignore = "requires isolated Linux guest with ptrace"]
fn forced_import_sigkill_recovers_before_reopen() {
    let sandbox = Sandbox::new();
    let source = SourceFixture::new(sandbox.root.join("source"));
    source.create_dirs();
    source.write_lock();
    write_private_file(&source.config_dir.join("settings.toml"), SETTINGS_BYTES);
    write_private_file(
        &source.data_dir.join("subscriptions.json"),
        SUBSCRIPTIONS_BYTES,
    );
    let target = SystemWorkspace::new(sandbox.root.join("target"));
    target.create_workspace_dirs();
    let settings_path = target.config_dir.join("settings.toml");
    let subscriptions_path = target.data_dir.join("subscriptions.json");
    write_private_file(&settings_path, ORIGINAL_SETTINGS_BYTES);
    assert_absent(&subscriptions_path);
    let journal_path = target.state_dir.join(JOURNAL_FILE);
    let backup_dir = target.state_dir.join(BACKUP_DIR);

    let source_before = snapshot_tree(&source.root);
    run_import_traced_until_settings_replaced(
        target.import_command(&source, Some(&source.runtime_dir), true),
        &sandbox.logs,
        "forced-import-traced",
        &settings_path,
        SETTINGS_BYTES,
        &journal_path,
        COMMAND_TIMEOUT,
    );

    assert_eq!(
        snapshot_tree(&source.root),
        source_before,
        "interrupted forced import must leave source unchanged"
    );
    assert_file_bytes(&settings_path, SETTINGS_BYTES);
    assert_absent(&subscriptions_path);

    let journal_before = fs::read(&journal_path).expect("read killed import journal");
    let journal: Value = serde_json::from_slice(&journal_before).expect("parse import journal");
    let entries = journal["entries"]
        .as_array()
        .expect("journal entries array");
    let settings_target = path_string(&settings_path);
    let settings_entry = entries
        .iter()
        .find(|entry| entry["target"].as_str() == Some(settings_target.as_str()))
        .expect("journal entry for pinned settings");
    assert_eq!(settings_entry["replaced"], Value::Bool(false));
    let backup_path = PathBuf::from(
        settings_entry["backup_path"]
            .as_str()
            .expect("pinned settings backup path"),
    );
    assert_file_bytes(&backup_path, ORIGINAL_SETTINGS_BYTES);
    assert_mode(&backup_path, 0o600);
    let subscriptions_target = path_string(&subscriptions_path);
    let subscriptions_entry = entries
        .iter()
        .find(|entry| entry["target"].as_str() == Some(subscriptions_target.as_str()))
        .expect("journal entry for absent subscriptions");
    assert_eq!(subscriptions_entry["replaced"], Value::Bool(false));
    assert_eq!(subscriptions_entry["backup_path"], Value::Null);
    assert_file_bytes(&journal_path, &journal_before);

    let notify_path = sandbox.logs.join("notify-forced-pending.sock");
    let notify = UnixDatagram::bind(&notify_path).expect("bind pending import notify socket");
    notify
        .set_nonblocking(true)
        .expect("set notify socket nonblocking");
    let mut command = target.daemon_command();
    command.env("NOTIFY_SOCKET", &notify_path);
    let startup = run_command(
        command,
        &sandbox.logs,
        "daemon-forced-import-pending",
        DAEMON_STARTUP_TIMEOUT,
    );
    assert_exit(&startup, 1, "daemon startup with killed import record");
    assert!(
        startup.stderr.contains("import recovery is pending"),
        "expected import recovery gate diagnostic, got: {}",
        startup.stderr
    );
    assert!(
        !startup.stderr.contains("load settings"),
        "daemon must not open or warm the workspace before gating: {}",
        startup.stderr
    );
    assert_absent(&target.socket);
    assert_absent(&target.pid_file);
    assert_absent(&target.state_dir.join("logs"));
    let mut datagram = [0u8; 64];
    match notify.recv(&mut datagram) {
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("daemon reported readiness while import recovery was pending: {other:?}"),
    }
    assert_file_bytes(&settings_path, SETTINGS_BYTES);
    assert_absent(&subscriptions_path);
    assert_file_bytes(&backup_path, ORIGINAL_SETTINGS_BYTES);
    assert_file_bytes(&journal_path, &journal_before);

    let recover = run_command(
        target.recover_command(),
        &sandbox.logs,
        "recover-forced-kill",
        COMMAND_TIMEOUT,
    );
    assert_exit(&recover, 0, "forced import recovery");
    assert_file_bytes(&settings_path, ORIGINAL_SETTINGS_BYTES);
    assert_mode(&settings_path, 0o600);
    assert_absent(&subscriptions_path);
    assert_absent(&journal_path);
    assert_absent(&backup_path);
    assert_absent(&backup_dir);
    assert_eq!(
        snapshot_tree(&source.root),
        source_before,
        "recovery must leave source unchanged"
    );

    let live_notify_path = sandbox.logs.join("notify-forced-live.sock");
    let live_notify = UnixDatagram::bind(&live_notify_path).expect("bind live notify socket");
    let live_command = target.daemon_command();
    let mut daemon = spawn_live_daemon(
        live_command,
        &sandbox.logs,
        "daemon-forced-live",
        &live_notify_path,
    );
    wait_for_ready(&live_notify, &mut daemon, DAEMON_STARTUP_TIMEOUT);
    let socket_meta =
        fs::symlink_metadata(&target.socket).expect("read live daemon socket metadata");
    assert!(
        socket_meta.file_type().is_socket(),
        "expected unix socket at {}",
        target.socket.display()
    );
    let pid_text = fs::read_to_string(&target.pid_file)
        .unwrap_or_else(|err| panic!("read pid file {}: {err}", target.pid_file.display()));
    assert_eq!(
        pid_text,
        format!("{}\n", daemon.pid()),
        "unexpected pid file content in {}",
        target.pid_file.display()
    );
    assert_mode(&target.pid_file, 0o600);
    let status = daemon.terminate();
    assert_eq!(
        status.code(),
        Some(0),
        "live daemon SIGTERM exit; stderr:\n{}",
        daemon.stderr()
    );
    assert_absent(&target.socket);
    assert_absent(&target.pid_file);

    let source_cache = sandbox.root.join("source-cache");
    private_dir(&source_cache);
    let source_run = sandbox.root.join("source-run");
    private_dir(&source_run);
    let source_socket = source_run.join("v2ray-rsd.sock");
    let source_notify_path = sandbox.logs.join("notify-source-live.sock");
    let source_notify =
        UnixDatagram::bind(&source_notify_path).expect("bind source live notify socket");
    let mut source_command = Command::new(BIN);
    source_command
        .arg("--profile")
        .arg("test")
        .arg("--config-dir")
        .arg(&source.config_dir)
        .arg("--data-dir")
        .arg(&source.data_dir)
        .arg("--cache-dir")
        .arg(&source_cache)
        .arg("--runtime-dir")
        .arg(&source.runtime_dir)
        .arg("--state-dir")
        .arg(&source.state_dir)
        .arg("--socket")
        .arg(&source_socket)
        .arg("--log-level")
        .arg("error");
    let mut source_daemon = spawn_live_daemon(
        source_command,
        &sandbox.logs,
        "daemon-source-live",
        &source_notify_path,
    );
    wait_for_ready(&source_notify, &mut source_daemon, DAEMON_STARTUP_TIMEOUT);
    let status = source_daemon.terminate();
    assert_eq!(
        status.code(),
        Some(0),
        "source daemon SIGTERM exit; stderr:\n{}",
        source_daemon.stderr()
    );
    assert_absent(&source_socket);
    assert_absent(&source.runtime_dir.join("v2ray-rsd.pid"));
}

#[test]
fn recovery_preserves_concurrently_edited_output_and_backup() {
    let sandbox = Sandbox::new();
    let target = SystemWorkspace::new(sandbox.root.join("target"));
    target.create_workspace_dirs();
    let settings_path = target.config_dir.join("settings.toml");
    write_private_file(&settings_path, IMPORTED_SETTINGS_BYTES);
    let (restore, backup_path) = restore_entry(
        &target.state_dir,
        &settings_path,
        IMPORTED_SETTINGS_BYTES,
        "fixture-conflict.bak",
        ORIGINAL_SETTINGS_BYTES,
        ORIGINAL_SETTINGS_BYTES,
        0o600,
    );
    write_journal(&target.state_dir, vec![restore]);
    write_private_file(&settings_path, CONCURRENT_SETTINGS_BYTES);

    let recover = run_command(
        target.recover_command(),
        &sandbox.logs,
        "recover-conflict",
        COMMAND_TIMEOUT,
    );
    assert_exit(&recover, 0, "recovery with concurrent edit");
    assert!(
        recover.stderr.contains("concurrent edit"),
        "expected concurrent-edit warning, got: {}",
        recover.stderr
    );
    assert!(
        recover.stderr.contains("backup preserved"),
        "expected preserved-backup warning, got: {}",
        recover.stderr
    );
    assert_file_bytes(&settings_path, CONCURRENT_SETTINGS_BYTES);
    assert_file_bytes(&backup_path, ORIGINAL_SETTINGS_BYTES);
}

#[test]
fn recovery_rejects_corrupt_backup_without_restoring_any_output() {
    let sandbox = Sandbox::new();
    let target = SystemWorkspace::new(sandbox.root.join("target"));
    target.create_workspace_dirs();
    let settings_path = target.config_dir.join("settings.toml");
    let latency_path = target.state_dir.join("latency_snapshot.json");
    write_private_file(&settings_path, IMPORTED_SETTINGS_BYTES);
    write_private_file(&latency_path, IMPORTED_LATENCY_BYTES);

    let (settings_entry, settings_backup) = restore_entry(
        &target.state_dir,
        &settings_path,
        IMPORTED_SETTINGS_BYTES,
        "fixture-valid.bak",
        ORIGINAL_SETTINGS_BYTES,
        ORIGINAL_SETTINGS_BYTES,
        0o600,
    );
    let corrupt_backup_bytes = b"corrupted backup bytes\n";
    let (latency_entry, latency_backup) = restore_entry(
        &target.state_dir,
        &latency_path,
        IMPORTED_LATENCY_BYTES,
        "fixture-corrupt.bak",
        ORIGINAL_LATENCY_BYTES,
        corrupt_backup_bytes,
        0o600,
    );
    write_journal(&target.state_dir, vec![settings_entry, latency_entry]);
    let journal_path = target.state_dir.join(JOURNAL_FILE);
    let journal_before = fs::read(&journal_path).expect("read journal");

    let recover = run_command(
        target.recover_command(),
        &sandbox.logs,
        "recover-corrupt",
        COMMAND_TIMEOUT,
    );
    assert_exit(&recover, 1, "corrupt backup recovery");
    assert!(
        recover.stderr.contains("backup verification failed"),
        "expected corrupt-backup diagnostic, got: {}",
        recover.stderr
    );
    assert_file_bytes(&settings_path, IMPORTED_SETTINGS_BYTES);
    assert_file_bytes(&latency_path, IMPORTED_LATENCY_BYTES);
    assert_file_bytes(&settings_backup, ORIGINAL_SETTINGS_BYTES);
    assert_file_bytes(&latency_backup, corrupt_backup_bytes);
    assert_file_bytes(&journal_path, &journal_before);
}
