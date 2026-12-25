use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use tempfile::TempDir;
use v2ray_rs_process::{ProcessManager, ProcessState};

fn setup_dir() -> TempDir {
    TempDir::new().unwrap()
}

fn create_script(dir: &TempDir, name: &str, content: &str) -> PathBuf {
    let path = dir.path().join(name);
    let mut f = File::create(&path).unwrap();
    f.write_all(content.as_bytes()).unwrap();
    f.sync_all().unwrap();
    drop(f);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn create_config(dir: &TempDir) -> PathBuf {
    let path = dir.path().join("config.json");
    fs::write(&path, "{}").unwrap();
    path
}

fn pid_path(dir: &TempDir) -> PathBuf {
    dir.path().join("test.pid")
}

// `Running` is published only while the child still lives, so a fixture that
// exits at once can be gone before that check and fail the start with
// `ExitedBeforeReady`. A crashing fixture waits for a marker the test writes
// after `start()` returns.
fn release_wait(dir: &std::path::Path) -> String {
    let marker = dir.join("crash-release");
    let marker = marker.to_string_lossy().replace('\'', "'\\''");
    format!(
        "marker='{marker}'\n_wait_i=0\nwhile [ ! -e \"$marker\" ] && [ \"$_wait_i\" -lt 1000 ]; do _wait_i=$((_wait_i + 1)); sleep 0.01; done\n[ -e \"$marker\" ] || exit 99\n"
    )
}

fn release_crash(dir: &std::path::Path) {
    fs::write(dir.join("crash-release"), b"go\n").unwrap();
}

#[tokio::test]
async fn start_and_stop() {
    let dir = setup_dir();
    let binary = create_script(&dir, "backend", "#!/bin/sh\nwhile true; do sleep 1; done\n");
    let config = create_config(&dir);

    let mut mgr = ProcessManager::new(binary, config, pid_path(&dir), None);

    assert_eq!(mgr.state(), ProcessState::Stopped);

    mgr.start().await.unwrap();
    assert_eq!(mgr.state(), ProcessState::Running);

    mgr.stop().await.unwrap();
    assert_eq!(mgr.state(), ProcessState::Stopped);
}

#[tokio::test]
async fn restart_transitions() {
    let dir = setup_dir();
    let binary = create_script(&dir, "backend", "#!/bin/sh\nwhile true; do sleep 1; done\n");
    let config = create_config(&dir);

    let mut mgr = ProcessManager::new(binary, config, pid_path(&dir), None);

    mgr.start().await.unwrap();
    assert_eq!(mgr.state(), ProcessState::Running);

    mgr.restart().await.unwrap();
    assert_eq!(mgr.state(), ProcessState::Running);

    mgr.stop().await.unwrap();
    assert_eq!(mgr.state(), ProcessState::Stopped);
}

#[tokio::test]
async fn binary_not_found() {
    let dir = setup_dir();
    let config = create_config(&dir);
    let binary = dir.path().join("nonexistent");

    let mut mgr = ProcessManager::new(binary, config, pid_path(&dir), None);
    let result = mgr.start().await;

    assert!(result.is_err());
    assert!(matches!(mgr.state(), ProcessState::Error(_)));
}

#[tokio::test]
async fn config_missing() {
    let dir = setup_dir();
    let binary = create_script(&dir, "backend", "#!/bin/sh\nsleep 60\n");
    let config = dir.path().join("nonexistent.json");

    let mut mgr = ProcessManager::new(binary, config, pid_path(&dir), None);
    let result = mgr.start().await;

    assert!(result.is_err());
    assert!(matches!(mgr.state(), ProcessState::Error(_)));
}

#[tokio::test]
async fn pid_file_written_on_start() {
    let dir = setup_dir();
    let binary = create_script(&dir, "backend", "#!/bin/sh\nwhile true; do sleep 1; done\n");
    let config = create_config(&dir);
    let pid = pid_path(&dir);

    let mut mgr = ProcessManager::new(binary, config, pid.clone(), None);
    mgr.start().await.unwrap();

    assert!(pid.exists());

    mgr.stop().await.unwrap();

    assert!(!pid.exists());
}

#[tokio::test]
async fn log_capture() {
    let dir = setup_dir();
    let binary = create_script(
        &dir,
        "backend",
        "#!/bin/sh\necho 'hello stdout'\necho 'hello stderr' >&2\nsleep 60\n",
    );
    let config = create_config(&dir);

    let mut mgr = ProcessManager::new(binary, config, pid_path(&dir), None);
    mgr.start().await.unwrap();

    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    {
        let buf = mgr.log_buffer().lock().unwrap();
        let lines = buf.last_n(10);
        assert!(!lines.is_empty(), "should have captured log lines");
    }

    mgr.stop().await.unwrap();
}

#[tokio::test]
async fn shutdown_disables_auto_restart() {
    let dir = setup_dir();
    let binary = create_script(&dir, "backend", "#!/bin/sh\nwhile true; do sleep 1; done\n");
    let config = create_config(&dir);

    let mut mgr = ProcessManager::new(binary, config, pid_path(&dir), None);
    mgr.start().await.unwrap();

    mgr.shutdown().await.unwrap();
    assert_eq!(mgr.state(), ProcessState::Stopped);
}

#[tokio::test]
async fn stop_when_already_stopped() {
    let dir = setup_dir();
    let binary = create_script(&dir, "backend", "#!/bin/sh\nsleep 60\n");
    let config = create_config(&dir);

    let mut mgr = ProcessManager::new(binary, config, pid_path(&dir), None);
    let result = mgr.stop().await;

    assert!(result.is_ok());
    assert_eq!(mgr.state(), ProcessState::Stopped);
}

#[tokio::test]
async fn crash_detection() {
    let dir = setup_dir();
    let wait = release_wait(dir.path());
    let binary = create_script(&dir, "backend", &format!("#!/bin/sh\n{wait}exit 1\n"));
    let config = create_config(&dir);

    let mut mgr = ProcessManager::new(binary, config, pid_path(&dir), None);
    mgr.set_auto_restart(false);
    mgr.start().await.unwrap();
    release_crash(dir.path());

    let exit_code = mgr.wait_and_handle_exit().await.unwrap();
    assert_eq!(exit_code, Some(1));

    match mgr.state() {
        ProcessState::Error(_) => {}
        other => panic!("expected Error state, got {other:?}"),
    }
}

#[tokio::test]
async fn signal_death_is_treated_as_crash() {
    let dir = setup_dir();
    // The script kills itself with SIGKILL, so ExitStatus::code() is None — the
    // same shape as an OOM/segfault/external kill. This must count as an
    // unexpected crash (Error), not be mistaken for a clean stop (Stopped).
    let wait = release_wait(dir.path());
    let binary = create_script(&dir, "backend", &format!("#!/bin/sh\n{wait}kill -9 $$\n"));
    let config = create_config(&dir);

    let mut mgr = ProcessManager::new(binary, config, pid_path(&dir), None);
    mgr.set_auto_restart(false);
    mgr.start().await.unwrap();
    release_crash(dir.path());

    let exit_code = mgr.wait_and_handle_exit().await.unwrap();
    assert_eq!(exit_code, None);

    match mgr.state() {
        ProcessState::Error(_) => {}
        other => panic!("expected Error state after signal death, got {other:?}"),
    }
}
