use std::collections::VecDeque;
use std::future::Future;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread;

use serde_json::{Value, json};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::oneshot;
use v2ray_rs_core::rotating_log::DEFAULT_MAX_BYTES;
use v2ray_rs_protocol::DaemonClient;

use crate::input;
use crate::output::{self, CliError};
use crate::{Args, client, paths};

const DEFAULT_TAIL: usize = 20;
const LOG_FILE_NAME: &str = "v2ray-rsd.log";
const MAX_LINE_BYTES: u64 = 64 * 1024;
const MAX_TAIL_BYTES: u64 = DEFAULT_MAX_BYTES + MAX_LINE_BYTES;

pub async fn run(args: &Args, tail: Option<usize>, follow: bool) -> Result<(), CliError> {
    if follow {
        return follow_logs(args, tail).await;
    }

    let lines = read_tail(args, tail.unwrap_or(DEFAULT_TAIL))?;
    if args.json {
        let value = Value::Array(lines.iter().map(|line| json!({ "line": line })).collect());
        output::emit(true, value, "")
    } else if lines.is_empty() {
        Ok(())
    } else {
        output::emit(false, Value::Null, lines.join("\n"))
    }
}

fn read_tail(args: &Args, limit: usize) -> Result<Vec<String>, CliError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let resolved = paths::resolve(args).map_err(CliError::Usage)?;
    let path = resolved.paths.logs_dir().join(LOG_FILE_NAME);
    read_tail_path(&path, limit)
}

fn read_tail_path(path: &Path, limit: usize) -> Result<Vec<String>, CliError> {
    let file = match input::open_regular(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(log_read_error(path, &err)),
    };
    let metadata = file.metadata().map_err(|err| log_read_error(path, &err))?;
    if metadata.uid() != unsafe { libc::geteuid() } {
        return Err(CliError::Operation(format!(
            "daemon log {} is not owned by the current user",
            path.display()
        )));
    }
    if metadata.mode() & 0o022 != 0 {
        return Err(CliError::Operation(format!(
            "daemon log {} is writable by group or others",
            path.display()
        )));
    }
    if metadata.len() > MAX_TAIL_BYTES {
        return Err(log_size_error(path));
    }
    let mut reader = BufReader::new(file.take(MAX_TAIL_BYTES + 1));
    let mut lines: VecDeque<String> = VecDeque::with_capacity(limit.min(64));
    let mut buffer = Vec::new();
    let mut total = 0u64;
    loop {
        buffer.clear();
        let read = reader
            .read_until(b'\n', &mut buffer)
            .map_err(|err| log_read_error(path, &err))?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > MAX_TAIL_BYTES {
            return Err(log_size_error(path));
        }
        while buffer
            .last()
            .is_some_and(|&byte| byte == b'\n' || byte == b'\r')
        {
            buffer.pop();
        }
        let capped = cap_line(&buffer);
        if lines.len() == limit {
            lines.pop_front();
        }
        lines.push_back(capped);
    }
    Ok(lines.into())
}

fn cap_line(bytes: &[u8]) -> String {
    let slice = if bytes.len() as u64 > MAX_LINE_BYTES {
        &bytes[..MAX_LINE_BYTES as usize]
    } else {
        bytes
    };
    let mut line = String::from_utf8_lossy(slice).into_owned();
    if line.len() as u64 > MAX_LINE_BYTES {
        let mut cut = MAX_LINE_BYTES as usize;
        while !line.is_char_boundary(cut) {
            cut -= 1;
        }
        line.truncate(cut);
    }
    line
}

fn log_read_error(path: &Path, err: &io::Error) -> CliError {
    CliError::Operation(format!("read daemon log {}: {err}", path.display()))
}

fn log_size_error(path: &Path) -> CliError {
    CliError::Operation(format!(
        "daemon log {} exceeds {} bytes",
        path.display(),
        MAX_TAIL_BYTES
    ))
}

struct ShutdownSignals {
    sigint: Signal,
    sigterm: Signal,
}

impl ShutdownSignals {
    fn install() -> Result<Self, CliError> {
        let sigint = signal(SignalKind::interrupt())
            .map_err(|err| CliError::Operation(format!("install SIGINT handler: {err}")))?;
        let sigterm = signal(SignalKind::terminate())
            .map_err(|err| CliError::Operation(format!("install SIGTERM handler: {err}")))?;
        Ok(Self { sigint, sigterm })
    }

    async fn recv(&mut self) {
        tokio::select! {
            _ = self.sigint.recv() => {}
            _ = self.sigterm.recv() => {}
        }
    }
}

async fn handshake_with_cancel(
    args: &Args,
    signals: &mut ShutdownSignals,
) -> Result<Option<DaemonClient>, CliError> {
    let mut client = tokio::select! {
        biased;
        _ = signals.recv() => return Ok(None),
        result = client::connect(args) => result?,
    };
    tokio::select! {
        biased;
        _ = signals.recv() => return Ok(None),
        result = client.subscribe(false, true) => {
            result?;
        }
    }
    Ok(Some(client))
}

const WRITE_QUEUE_CAPACITY: usize = 1;

struct WriteJob {
    text: String,
    ack: oneshot::Sender<io::Result<()>>,
}

struct LogWriter {
    tx: SyncSender<WriteJob>,
}

impl LogWriter {
    fn spawn() -> Result<Self, CliError> {
        Self::spawn_with(|text| {
            let mut stdout = io::stdout().lock();
            stdout
                .write_all(text.as_bytes())
                .and_then(|()| stdout.flush())
        })
    }

    fn spawn_with<F>(mut write: F) -> Result<Self, CliError>
    where
        F: FnMut(&str) -> io::Result<()> + Send + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<WriteJob>(WRITE_QUEUE_CAPACITY);
        thread::Builder::new()
            .name("v2ray-rsctl-log-writer".to_owned())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let result = write(&job.text);
                    let failed = result.is_err();
                    let _ = job.ack.send(result);
                    if failed {
                        break;
                    }
                }
            })
            .map_err(|err| CliError::Operation(format!("spawn stdout writer: {err}")))?;
        Ok(Self { tx })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum WriteOutcome {
    Written,
    Cancelled,
}

async fn write_with_cancel<F: Future<Output = ()>>(
    writer: &LogWriter,
    cancel: F,
    text: String,
) -> Result<WriteOutcome, CliError> {
    let (ack, ack_rx) = oneshot::channel();
    let job = WriteJob { text, ack };
    match writer.tx.try_send(job) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => {
            return Err(CliError::Operation("stdout writer queue is full".into()));
        }
        Err(TrySendError::Disconnected(_)) => {
            return Err(CliError::Operation("stdout writer stopped".into()));
        }
    }
    tokio::select! {
        biased;
        _ = cancel => Ok(WriteOutcome::Cancelled),
        result = ack_rx => match result {
            Ok(Ok(())) => Ok(WriteOutcome::Written),
            Ok(Err(err)) => Err(stdout_error(err)),
            Err(_) => Err(CliError::Operation("stdout writer stopped".into())),
        }
    }
}

async fn follow_logs(args: &Args, tail: Option<usize>) -> Result<(), CliError> {
    let mut signals = ShutdownSignals::install()?;
    let mut client = match handshake_with_cancel(args, &mut signals).await? {
        Some(client) => client,
        None => return flush_stdout(),
    };
    let writer = LogWriter::spawn()?;

    if let Some(tail) = tail {
        let lines = read_tail(args, tail)?;
        for line in lines {
            let text = render_log_line(args.json, None, &line)?;
            if write_with_cancel(&writer, signals.recv(), text).await? == WriteOutcome::Cancelled {
                return Ok(());
            }
        }
    }

    loop {
        tokio::select! {
            biased;
            _ = signals.recv() => return Ok(()),
            batch = client.next_log() => {
                let batch = batch?;
                if batch.dropped > 0 {
                    let text = render_dropped(args.json, batch.dropped)?;
                    if write_with_cancel(&writer, signals.recv(), text).await?
                        == WriteOutcome::Cancelled
                    {
                        return Ok(());
                    }
                }
                for line in &batch.lines {
                    let text = render_log_line(args.json, Some(batch.generation), line)?;
                    if write_with_cancel(&writer, signals.recv(), text).await?
                        == WriteOutcome::Cancelled
                    {
                        return Ok(());
                    }
                }
            }
        }
    }
}

fn render_log_line(
    json_output: bool,
    generation: Option<u64>,
    line: &str,
) -> Result<String, CliError> {
    if json_output {
        let value = json!({
            "type": "line",
            "generation": generation.unwrap_or(0),
            "line": line,
        });
        render_json_line(&value)
    } else {
        Ok(format!("{line}\n"))
    }
}

fn render_dropped(json_output: bool, dropped: u64) -> Result<String, CliError> {
    if json_output {
        render_json_line(&json!({ "type": "dropped", "dropped": dropped }))
    } else {
        Ok(format!("notice: {dropped} backend log line(s) dropped\n"))
    }
}

fn render_json_line(value: &Value) -> Result<String, CliError> {
    let rendered = serde_json::to_string(value)
        .map_err(|err| CliError::Operation(format!("encode JSON output: {err}")))?;
    Ok(format!("{rendered}\n"))
}

fn flush_stdout() -> Result<(), CliError> {
    io::stdout().lock().flush().map_err(stdout_error)
}

fn stdout_error(err: io::Error) -> CliError {
    CliError::Operation(format!("write stdout: {err}"))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::AsyncRead;
    use tokio::net::UnixListener;
    use tokio::sync::oneshot;
    use v2ray_rs_protocol::{
        ExpectedIdentity, Frame, FrameReader, FrameWriter, HelloResponse, PROTOCOL_VERSION,
        Request, Response, Success,
    };

    use super::*;
    use crate::paths;

    async fn read_request<R: AsyncRead + Unpin>(reader: &mut FrameReader<R>) -> Request {
        match reader.read_frame().await.expect("read request frame") {
            Some(Frame::Request(request)) => request,
            other => panic!("expected request frame, got {other:?}"),
        }
    }

    async fn serve_handshake_stall(
        listener: UnixListener,
        hello: Option<HelloResponse>,
        ready: oneshot::Sender<()>,
    ) {
        let (stream, _) = listener.accept().await.expect("accept connection");
        let (read_half, write_half) = stream.into_split();
        let mut reader = FrameReader::new(read_half);
        let mut writer = FrameWriter::new(write_half);
        let hello_request = read_request(&mut reader).await;
        assert_eq!(hello_request.method_name(), "hello");
        if let Some(hello) = hello {
            let response =
                Response::success(hello_request.id, Success::Hello(hello)).expect("hello response");
            writer
                .write_frame(&Frame::Response(response))
                .await
                .expect("write hello response");
            let subscribe_request = read_request(&mut reader).await;
            assert_eq!(subscribe_request.method_name(), "subscribe");
        }
        let _ = ready.send(());
        std::future::pending::<()>().await;
    }

    fn hello_for(args: &Args) -> HelloResponse {
        let resolved = paths::resolve(args).expect("resolve paths");
        let expected = ExpectedIdentity::from_paths(&resolved.paths);
        HelloResponse {
            server_version: "test".into(),
            protocol_version: PROTOCOL_VERSION,
            capabilities: vec!["events".into(), "logs".into()],
            runtime_mode: expected.runtime_mode,
            profile: expected.profile,
            directories: expected.directories,
            daemon_uid: unsafe { libc::geteuid() },
        }
    }

    #[tokio::test]
    async fn follow_logs_cancels_connect_and_subscribe_handshake_on_signal() {
        for stall_during_subscribe in [false, true] {
            let dir = tempfile::tempdir().expect("tempdir");
            let socket = dir.path().join("daemon.sock");
            let listener = UnixListener::bind(&socket).expect("bind socket");
            let args = crate::test_args(dir.path(), &socket);
            let hello = stall_during_subscribe.then(|| hello_for(&args));
            let (ready_tx, ready_rx) = oneshot::channel();
            let server = tokio::spawn(serve_handshake_stall(listener, hello, ready_tx));
            let task = tokio::spawn(async move { follow_logs(&args, None).await });

            tokio::time::timeout(Duration::from_secs(2), ready_rx)
                .await
                .expect("handshake must start")
                .expect("ready signal");
            unsafe {
                libc::kill(libc::getpid(), libc::SIGINT);
            }
            let result = tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .expect("follow_logs must cancel during handshake")
                .expect("follow_logs task");
            assert!(
                result.is_ok(),
                "stall_during_subscribe={stall_during_subscribe}: {result:?}"
            );
            server.abort();
        }
    }

    #[cfg(unix)]
    #[test]
    fn read_tail_path_accepts_owner_only_and_rejects_group_or_other_write() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("v2ray-rsd.log");
        std::fs::write(&path, "line one\nline two\n").expect("write log");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("set owner-only mode");
        assert_eq!(
            read_tail_path(&path, 10).expect("owner-only log accepted"),
            vec!["line one".to_string(), "line two".to_string()]
        );

        for mode in [0o620, 0o602, 0o666] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
                .expect("set insecure mode");
            let error = read_tail_path(&path, 10).expect_err("writable group/other must fail");
            assert!(
                error.to_string().contains("writable by group or others"),
                "mode {mode:o}: {error}"
            );
        }

        let missing = dir.path().join("absent.log");
        assert!(
            read_tail_path(&missing, 10)
                .expect("missing log accepted")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn blocked_writer_cancels_on_signal_without_waiting() {
        let (started_tx, started_rx) = oneshot::channel();
        let mut started_tx = Some(started_tx);
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let writer = LogWriter::spawn_with(move |_| {
            if let Some(tx) = started_tx.take() {
                let _ = tx.send(());
            }
            let _ = release_rx.recv();
            Ok(())
        })
        .expect("spawn writer");
        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        let write = write_with_cancel(
            &writer,
            async move {
                let _ = cancel_rx.await;
            },
            "line\n".to_owned(),
        );
        tokio::pin!(write);

        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::select! {
                result = &mut write => panic!("write finished before writer blocked: {result:?}"),
                started = started_rx => started.expect("writer started"),
            }
        })
        .await
        .expect("writer must block");
        cancel_tx.send(()).expect("signal cancellation");
        let outcome = tokio::time::timeout(Duration::from_secs(2), write)
            .await
            .expect("blocked writer must not delay signal cancellation")
            .expect("write result");
        assert_eq!(outcome, WriteOutcome::Cancelled);
        let _ = release_tx.send(());
    }
}
