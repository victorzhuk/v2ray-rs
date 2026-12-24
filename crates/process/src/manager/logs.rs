use super::*;

const FILE_BATCH_LINES: usize = 256;
const FILE_BATCH_INTERVAL: Duration = Duration::from_millis(50);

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
) {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut flush = tokio::time::interval(FILE_BATCH_INTERVAL);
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
        match result {
            Ok(Some(line)) => {
                let line = strip_ansi(&line).into_owned();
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
                next = Box::pin(read_bounded_line(&mut reader, &mut buf, MAX_LOG_LINE_BYTES));
            }
            Ok(None) | Err(_) => break,
        }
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
