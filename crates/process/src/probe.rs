use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use thiserror::Error;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};

use crate::manager::{config_credentials, sanitize_backend_output};
use crate::spawn::spawn_with_etxtbsy_retry;

const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const STDERR_RING_CAP: usize = 64 * 1024;

#[derive(Debug, Error)]
pub enum ProbeError {
    #[error("failed to spawn probe backend: {0}")]
    Spawn(std::io::Error),
    #[error("probe API did not become reachable within {0:?}")]
    ApiNotReady(Duration),
    #[error("probe backend exited early: {0}")]
    ExitedEarly(String),
    #[error("probe backend was killed")]
    Killed,
    #[error("failed to wait for probe backend: {0}")]
    Wait(std::io::Error),
}

/// An isolated, short-lived backend instance used solely for Real Delay probes.
///
/// Unlike [`crate::ProcessManager`], `ProbeRunner` does not publish process
/// state events, does not auto-restart on crash, and does not write a PID file.
/// On `Drop` it sends `SIGKILL` to any surviving child to prevent orphans.
pub struct ProbeRunner {
    binary: PathBuf,
    config_path: PathBuf,
    api_port: u16,
    child: Option<Child>,
    stderr_buf: Arc<Mutex<VecDeque<u8>>>,
    stderr_task: Option<JoinHandle<()>>,
    term_sent: bool,
    kill_sent: bool,
}

impl ProbeRunner {
    pub fn new(binary: PathBuf, config_path: PathBuf, api_port: u16) -> Self {
        Self {
            binary,
            config_path,
            api_port,
            child: None,
            stderr_buf: Arc::new(Mutex::new(VecDeque::new())),
            stderr_task: None,
            term_sent: false,
            kill_sent: false,
        }
    }

    #[must_use]
    pub fn api_port(&self) -> u16 {
        self.api_port
    }

    /// Spawns the ephemeral backend with the generated probe config. Cleanup on
    /// cancellation or drop relies on `kill_on_drop(true)`, explicit `stop()`,
    /// and `Drop` `SIGKILL` (avoiding Linux `PR_SET_PDEATHSIG`, which binds to
    /// the spawning Tokio worker thread rather than the process).
    pub async fn start(&mut self) -> Result<(), ProbeError> {
        let binary = self.binary.clone();
        let config_path = self.config_path.clone();
        let mut child = spawn_with_etxtbsy_retry(move || {
            let mut cmd = Command::new(&binary);
            cmd.arg("run")
                .arg("-c")
                .arg(&config_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            cmd
        })
        .await
        .map_err(ProbeError::Spawn)?;
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
        self.stderr_buf
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        if let Some(mut stderr) = child.stderr.take() {
            let ring = Arc::clone(&self.stderr_buf);
            self.stderr_task = Some(tokio::spawn(async move {
                let mut chunk = [0u8; 4096];
                while let Ok(read) = stderr.read(&mut chunk).await {
                    if read == 0 {
                        break;
                    }
                    let mut buf = ring.lock().unwrap_or_else(|e| e.into_inner());
                    let slice = if read > STDERR_RING_CAP {
                        &chunk[read - STDERR_RING_CAP..read]
                    } else {
                        &chunk[..read]
                    };
                    let overflow = (buf.len() + slice.len()).saturating_sub(STDERR_RING_CAP);
                    if overflow > 0 {
                        let drop_count = overflow.min(buf.len());
                        buf.drain(..drop_count);
                    }
                    buf.extend(slice);
                }
            }));
        }
        self.child = Some(child);
        self.term_sent = false;
        self.kill_sent = false;
        Ok(())
    }

    /// Polls the loopback API port until it accepts a connection or `timeout`
    /// elapses. If the child exits during the wait, returns `ExitedEarly` with
    /// the captured stderr, masked of the config's credentials.
    pub async fn wait_ready(&mut self, timeout: Duration) -> Result<(), ProbeError> {
        let deadline = Instant::now() + timeout;
        let mut backoff = Duration::from_millis(25);
        loop {
            if let Some(child) = self.child.as_mut()
                && let Ok(Some(status)) = child.try_wait()
            {
                let stderr = self.drain_stderr().await;
                let credentials = config_credentials(&self.config_path);
                let stderr = sanitize_backend_output(&stderr, credentials.as_deref());
                return Err(ProbeError::ExitedEarly(format!(
                    "exit status {status}: {stderr}"
                )));
            }

            if Instant::now() >= deadline {
                return Err(ProbeError::ApiNotReady(timeout));
            }

            match tokio::time::timeout_at(
                deadline,
                TcpStream::connect(("127.0.0.1", self.api_port)),
            )
            .await
            {
                Ok(Ok(_)) => return Ok(()),
                Ok(Err(_)) => {}
                Err(_) => return Err(ProbeError::ApiNotReady(timeout)),
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ProbeError::ApiNotReady(timeout));
            }

            sleep(backoff.min(remaining)).await;
            backoff = (backoff * 2).min(Duration::from_millis(200));
        }
    }

    /// Stops the ephemeral backend: SIGTERM once, then SIGKILL after 5 seconds.
    /// The wait after SIGKILL is bounded too. A timeout keeps the child and its
    /// signal flags so a retry resumes from the same escalation stage.
    pub async fn stop(&mut self) -> Result<(), ProbeError> {
        let Some(child) = self.child.as_mut() else {
            self.finish_stderr_task().await;
            return Ok(());
        };
        if !self.term_sent {
            if let Some(pid) = child.id() {
                let _ = kill(Pid::from_raw(pid as i32), Signal::SIGTERM);
            }
            self.term_sent = true;
        }
        if !self.kill_sent {
            match tokio::time::timeout(STOP_TIMEOUT, child.wait()).await {
                Ok(status) => {
                    status.map_err(ProbeError::Wait)?;
                    self.child = None;
                    self.finish_stderr_task().await;
                    return Ok(());
                }
                Err(_) => {
                    child.start_kill().map_err(ProbeError::Wait)?;
                    self.kill_sent = true;
                }
            }
        }
        match tokio::time::timeout(STOP_TIMEOUT, child.wait()).await {
            Ok(status) => {
                status.map_err(ProbeError::Wait)?;
                self.child = None;
                self.finish_stderr_task().await;
                Ok(())
            }
            Err(_) => Err(ProbeError::Wait(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "probe backend did not exit after SIGKILL",
            ))),
        }
    }

    async fn finish_stderr_task(&mut self) {
        if let Some(mut task) = self.stderr_task.take()
            && tokio::time::timeout(Duration::from_millis(500), &mut task)
                .await
                .is_err()
        {
            task.abort();
        }
    }

    async fn drain_stderr(&mut self) -> String {
        self.finish_stderr_task().await;
        let bytes: Vec<u8> = self
            .stderr_buf
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .copied()
            .collect();
        String::from_utf8_lossy(&bytes).trim().to_string()
    }
}

impl Drop for ProbeRunner {
    fn drop(&mut self) {
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
        if let Some(child) = self.child.as_mut()
            && !self.kill_sent
        {
            if let Some(pid) = child.id() {
                log::warn!("ProbeRunner dropped with live child (pid {pid}); sending SIGKILL");
            }
            let _ = child.start_kill();
            self.kill_sent = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::CONFIG_DIAGNOSTIC_SUPPRESSED;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    // A fake backend that ignores its args and stays alive without ever opening
    // the API port.
    fn fake_sleeper_binary(dir: &std::path::Path) -> PathBuf {
        let path = dir.join("fake-backend");
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "#!/bin/sh\nexec sleep 30").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn pid_alive(pid: i32) -> bool {
        kill(Pid::from_raw(pid), None).is_ok()
    }

    #[tokio::test]
    async fn start_wait_ready_times_out_then_stop() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_sleeper_binary(dir.path());
        let config = dir.path().join("probe.json");
        std::fs::write(&config, "{}").unwrap();

        // Bind a port then drop it to get an unused loopback port.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let mut runner = ProbeRunner::new(binary, config, port);
        runner.start().await.unwrap();
        let pid = {
            // child is private; verify liveness via stop afterwards
            assert!(runner.child.is_some());
            runner.child.as_ref().unwrap().id().unwrap() as i32
        };
        assert!(pid_alive(pid));

        let result = runner.wait_ready(Duration::from_millis(300)).await;
        assert!(matches!(result, Err(ProbeError::ApiNotReady(_))));

        runner.stop().await.unwrap();
        // Give the kernel a moment to reap.
        sleep(Duration::from_millis(100)).await;
        assert!(!pid_alive(pid));
    }

    // A fake backend that prints one line and fails without opening the API
    // port.
    fn fake_rejecting_binary(dir: &std::path::Path, line: &str) -> PathBuf {
        let path = dir.join("fake-backend");
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "#!/bin/sh\necho '{line}' >&2\nexit 1").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    async fn exited_early(dir: &std::path::Path, line: &str, config: &str) -> String {
        let binary = fake_rejecting_binary(dir, line);
        let config_path = dir.join("probe.json");
        std::fs::write(&config_path, config).unwrap();

        let mut runner = ProbeRunner::new(binary, config_path, 1);
        runner.start().await.unwrap();
        match runner.wait_ready(Duration::from_secs(5)).await {
            Err(ProbeError::ExitedEarly(text)) => text,
            other => panic!("expected ExitedEarly, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn exited_early_masks_config_credentials_in_stderr() {
        use v2ray_rs_core::config::REDACTED_CREDENTIAL;
        let dir = tempfile::tempdir().unwrap();

        let text = exited_early(
            dir.path(),
            "FATAL[0000] initialize outbound/trojan[proxy-0]: server refused password probe-secret-91c4",
            r#"{"outbounds":[{"type":"trojan","password":"probe-secret-91c4"}]}"#,
        )
        .await;

        assert!(!text.contains("probe-secret-91c4"), "{text}");
        assert!(text.contains(REDACTED_CREDENTIAL), "{text}");
    }

    #[tokio::test]
    async fn exited_early_suppresses_stderr_when_config_cannot_be_read_for_redaction() {
        let dir = tempfile::tempdir().unwrap();

        let text = exited_early(
            dir.path(),
            "FATAL leaked-probe-output",
            r#"{"password":"leaked-probe-output""#,
        )
        .await;

        assert!(!text.contains("leaked-probe-output"), "{text}");
        assert!(text.ends_with(CONFIG_DIAGNOSTIC_SUPPRESSED), "{text}");
    }

    #[tokio::test]
    async fn cancelled_stop_keeps_child_for_retry() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("fake-terminating-backend");
        let mut f = std::fs::File::create(&binary).unwrap();
        writeln!(f, "#!/bin/sh\ntrap '' TERM\n: > \"$3.ready\"\nsleep 0.5").unwrap();
        drop(f);
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = dir.path().join("probe.json");
        std::fs::write(&config, "{}").unwrap();
        let ready = dir.path().join("probe.json.ready");

        let mut runner = ProbeRunner::new(binary, config, 1);
        runner.start().await.unwrap();
        let pid = runner.child.as_ref().unwrap().id().unwrap() as i32;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !ready.exists() {
            assert!(
                Instant::now() < deadline,
                "fake backend did not become ready"
            );
            sleep(Duration::from_millis(10)).await;
        }

        let cancelled = tokio::time::timeout(Duration::from_millis(50), runner.stop()).await;
        assert!(cancelled.is_err(), "stop should still wait for the child");
        assert_eq!(
            runner.child.as_ref().and_then(Child::id),
            Some(pid as u32),
            "cancelled stop must keep the child for a later stop"
        );
        assert!(pid_alive(pid));

        runner.stop().await.unwrap();
        assert!(runner.child.is_none());
        assert!(!pid_alive(pid));
    }

    #[tokio::test]
    async fn stop_times_out_after_sigkill_and_retry_keeps_child() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_sleeper_binary(dir.path());
        let config = dir.path().join("probe.json");
        std::fs::write(&config, "{}").unwrap();

        let mut runner = ProbeRunner::new(binary, config, 1);
        runner.start().await.unwrap();
        let pid = runner.child.as_ref().unwrap().id().unwrap() as i32;
        assert!(pid_alive(pid));

        tokio::time::pause();
        // A backend that outlives SIGKILL is not reachable unprivileged; mark
        // the escalation state so stop goes straight to the post-kill wait.
        runner.term_sent = true;
        runner.kill_sent = true;

        for _ in 0..2 {
            let err = runner.stop().await.unwrap_err();
            match err {
                ProbeError::Wait(e) => assert_eq!(e.kind(), std::io::ErrorKind::TimedOut),
                other => panic!("expected wait timeout, got {other:?}"),
            }
            assert_eq!(
                runner.child.as_ref().and_then(Child::id),
                Some(pid as u32),
                "a timed-out stop must keep the child for retry"
            );
            assert!(runner.term_sent && runner.kill_sent);
        }
        tokio::time::resume();

        assert!(pid_alive(pid));
        kill(Pid::from_raw(pid), Signal::SIGKILL).unwrap();
        runner.stop().await.unwrap();
        assert!(runner.child.is_none());
        sleep(Duration::from_millis(100)).await;
        assert!(!pid_alive(pid));
    }

    #[tokio::test]
    async fn drop_kills_child() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_sleeper_binary(dir.path());
        let config = dir.path().join("probe.json");
        std::fs::write(&config, "{}").unwrap();

        let mut runner = ProbeRunner::new(binary, config, 1);
        runner.start().await.unwrap();
        let pid = runner.child.as_ref().unwrap().id().unwrap() as i32;
        assert!(pid_alive(pid));

        drop(runner);
        sleep(Duration::from_millis(150)).await;
        assert!(!pid_alive(pid));
    }

    #[tokio::test]
    async fn spawning_thread_exit_does_not_kill_probe_child() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_sleeper_binary(dir.path());
        let config = dir.path().join("probe.json");
        std::fs::write(&config, "{}").unwrap();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let mut runner = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let mut runner = ProbeRunner::new(binary, config, port);
                runner.start().await.unwrap();
                runner
            })
        })
        .join()
        .unwrap();

        sleep(Duration::from_millis(150)).await;
        let pid = runner.child.as_ref().unwrap().id().unwrap() as i32;
        assert!(
            pid_alive(pid),
            "probe child should outlive the OS thread that spawned it"
        );

        runner.stop().await.unwrap();
        sleep(Duration::from_millis(100)).await;
        assert!(!pid_alive(pid));
    }

    #[tokio::test]
    async fn verbose_stderr_drains_continuously_into_bounded_ring() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("verbose-backend");
        let mut f = std::fs::File::create(&binary).unwrap();
        writeln!(
            f,
            "#!/bin/sh\nhead -c 163840 /dev/zero | tr '\\0' 'E' >&2\necho 'tail-marker' >&2\nexit 1"
        )
        .unwrap();
        drop(f);
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = dir.path().join("probe.json");
        std::fs::write(&config, "{}").unwrap();

        let mut runner = ProbeRunner::new(binary, config, 1);
        runner.start().await.unwrap();
        let err = tokio::time::timeout(
            Duration::from_secs(5),
            runner.wait_ready(Duration::from_secs(5)),
        )
        .await
        .expect("wait_ready must not deadlock on >64 KiB stderr")
        .unwrap_err();
        match err {
            ProbeError::ExitedEarly(text) => {
                assert!(text.contains("tail-marker"), "{text}");
                assert!(runner.stderr_buf.lock().unwrap().len() <= STDERR_RING_CAP);
            }
            other => panic!("expected ExitedEarly, got {other:?}"),
        }
        runner.stop().await.unwrap();
    }

    #[tokio::test]
    async fn verbose_stderr_does_not_block_live_backend() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("verbose-live-backend");
        let ready = dir.path().join("ready");
        let mut f = std::fs::File::create(&binary).unwrap();
        writeln!(
            f,
            "#!/bin/sh\nhead -c 163840 /dev/zero | tr '\\0' 'E' >&2\n: > '{}'\nexec sleep 30",
            ready.display()
        )
        .unwrap();
        drop(f);
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = dir.path().join("probe.json");
        std::fs::write(&config, "{}").unwrap();

        let mut runner = ProbeRunner::new(binary, config, 1);
        runner.start().await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready.exists() {
            assert!(Instant::now() < deadline, "backend blocked writing stderr");
            sleep(Duration::from_millis(10)).await;
        }
        assert!(runner.stderr_buf.lock().unwrap().len() <= STDERR_RING_CAP);
        runner.stop().await.unwrap();
    }
}
