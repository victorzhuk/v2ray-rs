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

    fn push_chunk(&mut self, chunk: String, truncated: bool) -> String {
        let mut combined = std::mem::take(&mut self.held);
        combined.push_str(&chunk);
        let redacted = self.sanitize(&combined);
        let hold = if truncated { self.hold() } else { 0 };
        if hold == 0 {
            return redacted;
        }
        let split = redacted.floor_char_boundary(redacted.len().saturating_sub(hold));
        self.held.push_str(&redacted[split..]);
        redacted[..split].to_string()
    }

    #[cfg(test)]
    fn push(&mut self, chunk: String) -> String {
        let truncated = chunk.len() >= MAX_LOG_LINE_BYTES;
        self.push_chunk(chunk, truncated)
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
    let mut next = Box::pin(crate::spawn::read_bounded_chunk(
        &mut reader,
        &mut buf,
        MAX_LOG_LINE_BYTES,
    ));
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
            Ok(Some((chunk, truncated))) => {
                let line = redactor.push_chunk(chunk, truncated);
                if truncated && line.is_empty() {
                    next = Box::pin(crate::spawn::read_bounded_chunk(
                        &mut reader,
                        &mut buf,
                        MAX_LOG_LINE_BYTES,
                    ));
                    continue;
                }
                (Some(line), false)
            }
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
        next = Box::pin(crate::spawn::read_bounded_chunk(
            &mut reader,
            &mut buf,
            MAX_LOG_LINE_BYTES,
        ));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redactor_masks_secret_straddling_hold_boundary() {
        let secret = "SECRET-TOKEN-123456";
        let mut redactor = StreamRedactor::new(Some(Arc::new(vec![secret.to_string()])));
        let hold = redactor.hold();
        let prefix_len = MAX_LOG_LINE_BYTES - hold - 4;
        let mut chunk = "a".repeat(prefix_len);
        chunk.push_str(secret);
        let pad = MAX_LOG_LINE_BYTES - chunk.len();
        chunk.push_str(&"b".repeat(pad));

        let mut emitted = redactor.push(chunk);
        if let Some(tail) = redactor.finish() {
            emitted.push_str(&tail);
        }

        assert!(!emitted.contains("SECRET"), "{emitted}");
        assert!(!emitted.contains("123456"), "{emitted}");
        assert!(emitted.contains(REDACTED_CREDENTIAL));
    }

    #[test]
    fn redactor_masks_secret_straddling_chunk_boundary() {
        let secret = "SECRET-TOKEN-123456";
        let mut redactor = StreamRedactor::new(Some(Arc::new(vec![secret.to_string()])));
        let mut chunk1 = "a".repeat(MAX_LOG_LINE_BYTES - 7);
        chunk1.push_str(&secret[..7]);
        let chunk2 = format!("{} tail", &secret[7..]);

        let first = redactor.push(chunk1);
        let second = redactor.push(chunk2);
        let tail = redactor.finish().unwrap_or_default();
        let full = format!("{first}{second}{tail}");

        assert!(!full.contains("SECRET-"));
        assert!(!full.contains("123456"));
        assert!(full.contains(REDACTED_CREDENTIAL));
    }

    #[tokio::test]
    async fn capture_stream_preserves_utf8_and_masks_split_secrets() {
        let needle = "example-masked-marker";
        let mut payload = "x".repeat(MAX_LOG_LINE_BYTES - 2);
        payload.push('🦀');
        payload.push('y');
        payload.push_str(&"z".repeat(MAX_LOG_LINE_BYTES - 12));
        payload.push_str(needle);
        payload.push_str(" end\n");

        let (tx, _rx) = broadcast::channel(16);
        let buffer = Arc::new(Mutex::new(LogBuffer::new()));
        capture_stream(
            std::io::Cursor::new(payload.into_bytes()),
            "stderr",
            LogLine::stderr,
            tx,
            Arc::clone(&buffer),
            None,
            Some(Arc::new(vec![needle.to_string()])),
        )
        .await;

        let combined: String = buffer
            .lock()
            .unwrap()
            .last_n(10)
            .iter()
            .map(|l| l.content.as_str())
            .collect();
        assert!(combined.contains('🦀'));
        assert!(!combined.contains('\u{FFFD}'));
        assert!(!combined.contains("example"));
        assert!(!combined.contains("masked-marker"));
        assert!(combined.contains(REDACTED_CREDENTIAL));
    }
}
