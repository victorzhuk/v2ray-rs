use std::time::Duration;

use tokio::io::AsyncBufReadExt;
use tokio::process::{Child, Command};
use tokio::time::sleep;

pub(crate) const MAX_LOG_LINE_BYTES: usize = 16 * 1024;
pub(crate) const MAX_HELPER_OUTPUT_LINES: usize = 1024;

/// Reads one line or bounded chunk from `reader`, capping allocation at
/// `max_bytes`. Returns `(text, truncated)` where `truncated` is `true` when
/// the stream hit `max_bytes` before a newline. `buf` retains any 0..=3 bytes
/// held back from a UTF-8 cut on the previous call; callers must not clear it
/// between calls on the same stream.
pub(crate) async fn read_bounded_chunk<R>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<Option<(String, bool)>>
where
    R: AsyncBufReadExt + Unpin,
{
    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            let line = String::from_utf8_lossy(buf).into_owned();
            buf.clear();
            return Ok(Some((line, false)));
        }

        let remaining = max_bytes.saturating_sub(buf.len());
        if let Some(nl) = chunk.iter().take(remaining).position(|&b| b == b'\n') {
            buf.extend_from_slice(&chunk[..nl]);
            reader.consume(nl + 1);
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            let line = String::from_utf8_lossy(buf).into_owned();
            buf.clear();
            return Ok(Some((line, false)));
        }

        let take = chunk.len().min(remaining);
        buf.extend_from_slice(&chunk[..take]);
        reader.consume(take);

        if buf.len() >= max_bytes {
            let cut = utf8_cut_point(buf);
            let line = String::from_utf8_lossy(&buf[..cut]).into_owned();
            buf.drain(..cut);
            return Ok(Some((line, true)));
        }
    }
}

/// Backs up at most 3 bytes so a cut at `max_bytes` does not split a trailing
/// incomplete multi-byte UTF-8 sequence.
fn utf8_cut_point(buf: &[u8]) -> usize {
    let start = buf.len().saturating_sub(3);
    let mut pos = buf.len();
    while pos > start {
        pos -= 1;
        if (buf[pos] & 0xC0) != 0x80 {
            if let Err(err) = std::str::from_utf8(&buf[pos..])
                && err.valid_up_to() == 0
                && err.error_len().is_none()
            {
                return if pos > 0 { pos } else { buf.len() };
            }
            break;
        }
    }
    buf.len()
}

/// Reads one line from `reader`, capping allocation at `max_bytes` so a
/// newline-free stream cannot grow the heap unboundedly.
pub(crate) async fn read_bounded_line<R>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<Option<String>>
where
    R: AsyncBufReadExt + Unpin,
{
    Ok(read_bounded_chunk(reader, buf, max_bytes)
        .await?
        .map(|(line, _)| line))
}

/// Spawns a child process, retrying on `ETXTBSY` which can occur on overlayfs
/// (e.g. Docker containers) when a binary is written and immediately executed.
///
/// `build` is invoked once per attempt so a fresh `Command` (including any
/// `pre_exec` hooks) is constructed each time.
pub(crate) async fn spawn_with_etxtbsy_retry<F>(mut build: F) -> std::io::Result<Child>
where
    F: FnMut() -> Command,
{
    const MAX_RETRIES: u32 = 5;
    for attempt in 0..MAX_RETRIES {
        match build().spawn() {
            Ok(child) => return Ok(child),
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                if attempt == MAX_RETRIES - 1 {
                    return Err(e);
                }
                sleep(Duration::from_millis(50)).await;
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    #[tokio::test]
    async fn read_bounded_line_caps_newline_free_stream() {
        let payload = vec![b'a'; MAX_LOG_LINE_BYTES * 2 + 123];
        let mut reader = BufReader::new(std::io::Cursor::new(payload));
        let mut buf = Vec::new();
        let mut chunks = Vec::new();

        while let Some(line) = read_bounded_line(&mut reader, &mut buf, MAX_LOG_LINE_BYTES)
            .await
            .unwrap()
        {
            assert!(line.len() <= MAX_LOG_LINE_BYTES);
            chunks.push(line.len());
        }

        assert_eq!(chunks, vec![MAX_LOG_LINE_BYTES, MAX_LOG_LINE_BYTES, 123]);
    }

    #[tokio::test]
    async fn read_bounded_line_strips_crlf() {
        let mut reader = BufReader::new(std::io::Cursor::new(b"one\r\ntwo\nthree".as_slice()));
        let mut buf = Vec::new();
        assert_eq!(
            read_bounded_line(&mut reader, &mut buf, MAX_LOG_LINE_BYTES)
                .await
                .unwrap()
                .as_deref(),
            Some("one")
        );
        assert_eq!(
            read_bounded_line(&mut reader, &mut buf, MAX_LOG_LINE_BYTES)
                .await
                .unwrap()
                .as_deref(),
            Some("two")
        );
        assert_eq!(
            read_bounded_line(&mut reader, &mut buf, MAX_LOG_LINE_BYTES)
                .await
                .unwrap()
                .as_deref(),
            Some("three")
        );
        assert_eq!(
            read_bounded_line(&mut reader, &mut buf, MAX_LOG_LINE_BYTES)
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn read_bounded_chunk_preserves_multibyte_utf8_across_boundary() {
        for ch in ["é", "ж", "🦀"] {
            let mut payload = vec![b'a'; 15];
            payload.extend_from_slice(ch.as_bytes());
            payload.extend_from_slice(b"tail");
            let mut reader = BufReader::with_capacity(1, std::io::Cursor::new(payload.clone()));
            let mut buf = Vec::new();
            let mut out = String::new();
            let mut saw_truncated = false;
            while let Some((chunk, truncated)) =
                read_bounded_chunk(&mut reader, &mut buf, 16).await.unwrap()
            {
                assert!(!chunk.contains('\u{FFFD}'), "{ch}: {chunk:?}");
                saw_truncated |= truncated;
                out.push_str(&chunk);
            }
            assert!(saw_truncated);
            assert_eq!(out.as_bytes(), payload.as_slice());
        }
    }

    #[tokio::test]
    async fn read_bounded_chunk_makes_progress_on_invalid_trailing_bytes() {
        let payload = vec![b'a', b'b', 0xFF, 0x80, b'c'];
        let mut reader = BufReader::new(std::io::Cursor::new(payload));
        let mut buf = Vec::new();
        let mut out = String::new();
        while let Some((chunk, _)) = read_bounded_chunk(&mut reader, &mut buf, 3).await.unwrap() {
            out.push_str(&chunk);
        }
        assert!(out.ends_with('c'), "{out:?}");
    }
}
