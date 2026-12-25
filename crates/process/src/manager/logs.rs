use super::*;

const FILE_BATCH_LINES: usize = 256;
const FILE_BATCH_INTERVAL: Duration = Duration::from_millis(50);

/// Masks the credentials of one captured stream. The log broadcast, the log
/// buffer (exit reasons read it back), the log file and the warning toast all
/// take these lines, so nothing downstream sees them unmasked.
///
/// A chunk the reader cut at `MAX_LOG_LINE_BYTES` holds back its tail until the
/// next chunk (or the end of the stream) arrives, so the cut cannot split a
/// credential and leak a fragment of it.
struct StreamRedactor {
    credentials: Option<Arc<Vec<String>>>,
    held: String,
}

impl StreamRedactor {
    fn new(credentials: Option<Arc<Vec<String>>>) -> Self {
        Self {
            credentials,
            held: String::new(),
        }
    }

    fn push(&mut self, chunk: String) -> String {
        let hold = if chunk.len() >= MAX_LOG_LINE_BYTES {
            self.hold()
        } else {
            0
        };
        let mut text = std::mem::take(&mut self.held);
        let split = ceil_char_boundary(&chunk, chunk.len().saturating_sub(hold));
        text.push_str(&chunk[..split]);
        self.held.push_str(&chunk[split..]);
        self.sanitize(&text)
    }

    fn finish(&mut self) -> Option<String> {
        let tail = std::mem::take(&mut self.held);
        (!tail.is_empty()).then(|| self.sanitize(&tail))
    }

    /// One byte less than the longest credential: the tail then holds every
    /// start of a credential a cut can leave behind.
    fn hold(&self) -> usize {
        self.credentials
            .as_deref()
            .and_then(|credentials| credentials.iter().map(String::len).max())
            .unwrap_or(0)
            .saturating_sub(1)
    }

    fn sanitize(&self, text: &str) -> String {
        sanitize_backend_output(text, self.credentials.as_deref().map(Vec::as_slice))
    }
}

fn ceil_char_boundary(text: &str, mut at: usize) -> usize {
    while !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

impl ProcessManager {
    pub(super) fn push_notice(&self, content: String) {
        write_stream_line(&self.log_writer, "notice", &content);
        let line = LogLine::stderr(content);
        self.log_buffer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(line.clone());
        self.state.emit(ProcessEvent::LogLine(line));
    }
    pub(super) fn capture_output(&mut self, child: &mut Child) {
        // The config the child was started with, read before any of its
        // output is published.
        let credentials = config_credentials(&self.config_path).map(Arc::new);
        if let Some(stdout) = child.stdout.take() {
            let tx = self.state.log_sender().clone();
            let buffer = Arc::clone(&self.log_buffer);
            let writer = self.log_writer.clone();
            self.log_handles.push(tokio::spawn(capture_stream(
                stdout,
                "stdout",
                LogLine::stdout,
                tx,
                buffer,
                writer,
                credentials.clone(),
            )));
        }

        if let Some(stderr) = child.stderr.take() {
            let tx = self.state.log_sender().clone();
            let buffer = Arc::clone(&self.log_buffer);
            let writer = self.log_writer.clone();
            self.log_handles.push(tokio::spawn(capture_stream(
                stderr,
                "stderr",
                LogLine::stderr,
                tx,
                buffer,
                writer,
                credentials.clone(),
            )));
        }
    }

    pub(super) async fn graceful_stop(&mut self) -> Result<(), ProcessError> {
        self.stop_child(true, self.stop_reason.as_str())
            .await
            .map(|_| ())
    }
}

async fn capture_stream(
    stream: impl tokio::io::AsyncRead + Unpin,
    name: &'static str,
    make: fn(String) -> LogLine,
    tx: broadcast::Sender<ProcessEvent>,
    buffer: Arc<Mutex<LogBuffer>>,
    writer: Option<Arc<RotatingFileWriter>>,
    credentials: Option<Arc<Vec<String>>>,
) {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut flush = tokio::time::interval(FILE_BATCH_INTERVAL);
    let mut redactor = StreamRedactor::new(credentials);
    let mut next = Box::pin(read_bounded_line(&mut reader, &mut buf, MAX_LOG_LINE_BYTES));
    loop {
        let result = tokio::select! {
            result = &mut next => result,
            _ = flush.tick(), if !lines.is_empty() => {
                flush_batch(writer.as_ref(), name, &mut lines).await;
                continue;
            }
        };
        drop(next);
        let (line, ended) = match result {
            Ok(Some(chunk)) => (Some(redactor.push(chunk)), false),
            Ok(None) | Err(_) => (redactor.finish(), true),
        };
        let Some(line) = line else {
            break;
        };
        let log_line = make(line.clone());
        let _ = tx.send(ProcessEvent::LogLine(log_line.clone()));
        buffer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(log_line);
        lines.push(line);
        if lines.len() >= FILE_BATCH_LINES {
            flush_batch(writer.as_ref(), name, &mut lines).await;
        }
        if ended {
            break;
        }
        next = Box::pin(read_bounded_line(&mut reader, &mut buf, MAX_LOG_LINE_BYTES));
    }
    flush_batch(writer.as_ref(), name, &mut lines).await;
}

async fn flush_batch(
    writer: Option<&Arc<RotatingFileWriter>>,
    name: &'static str,
    lines: &mut Vec<String>,
) {
    let Some(writer) = writer else {
        lines.clear();
        return;
    };
    write_batch(Arc::clone(writer), name, lines).await;
}

async fn write_batch(writer: Arc<RotatingFileWriter>, name: &'static str, lines: &mut Vec<String>) {
    if lines.is_empty() {
        return;
    }
    let batch = std::mem::take(lines);
    // Awaiting the batch keeps the file order and keeps one batch in flight
    // per stream.
    let _ = tokio::task::spawn_blocking(move || {
        for line in &batch {
            writer.append_line(name, line);
        }
    })
    .await;
}
