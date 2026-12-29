use std::borrow::Cow;
use std::fmt;
use std::io::{self, Write};

use serde_json::Value;
use v2ray_rs_protocol::{
    ClientError, DaemonStatus, ErrorCode, ProcessState, ProtocolError, RecoveryKind, RecoveryState,
};

#[derive(Debug)]
pub enum CliError {
    Usage(String),
    Client(ClientError),
    Operation(String),
}

impl From<ClientError> for CliError {
    fn from(error: ClientError) -> Self {
        Self::Client(error)
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(message) | Self::Operation(message) => f.write_str(message),
            Self::Client(error) => write_client_error(f, error),
        }
    }
}

impl std::error::Error for CliError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Client(error) => Some(error),
            Self::Usage(_) | Self::Operation(_) => None,
        }
    }
}

fn write_client_error(f: &mut fmt::Formatter<'_>, error: &ClientError) -> fmt::Result {
    match error {
        ClientError::Unreachable { path, source } => match source.kind() {
            io::ErrorKind::NotFound => write!(
                f,
                "cannot reach daemon at {}: socket not found; start v2ray-rsd or pass --socket {}",
                path.display(),
                path.display()
            ),
            io::ErrorKind::ConnectionRefused => write!(
                f,
                "cannot reach daemon at {}: connection refused; start v2ray-rsd or pass --socket {}",
                path.display(),
                path.display()
            ),
            io::ErrorKind::PermissionDenied => write!(
                f,
                "permission denied accessing daemon socket {}: join the v2ray-rs group or pass --socket {}",
                path.display(),
                path.display()
            ),
            _ => write!(
                f,
                "cannot reach daemon at {}: {source}; verify v2ray-rsd is running or pass --socket {}",
                path.display(),
                path.display()
            ),
        },
        ClientError::Unauthorized { path, reason } => write!(
            f,
            "daemon rejected authorization at {}: {reason}; join the v2ray-rs group or check the daemon and CLI versions",
            path.display()
        ),
        ClientError::Timeout { .. } | ClientError::Protocol(_) => write!(f, "{error}"),
    }
}

pub fn exit_code_for(error: &CliError) -> i32 {
    match error {
        CliError::Usage(_) => 2,
        CliError::Operation(_) => 1,
        CliError::Client(error) => match error {
            ClientError::Unreachable { source, .. } => match source.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => 3,
                io::ErrorKind::PermissionDenied => 4,
                _ => 1,
            },
            ClientError::Unauthorized { .. } => 4,
            ClientError::Timeout { .. } => 1,
            ClientError::Protocol(ProtocolError::Remote(body)) => match body.code {
                ErrorCode::VersionMismatch | ErrorCode::Unauthorized | ErrorCode::UnknownMethod => {
                    4
                }
                ErrorCode::ValidationFailed | ErrorCode::PayloadTooLarge => 2,
                ErrorCode::SettingsConflict | ErrorCode::RecoveryPending | ErrorCode::Internal => 1,
            },
            ClientError::Protocol(_) => 1,
        },
    }
}

pub fn emit(json: bool, value: Value, human: impl AsRef<str>) -> Result<(), CliError> {
    let rendered: Cow<'_, str> = if json {
        Cow::Owned(
            serde_json::to_string(&value)
                .map_err(|err| CliError::Operation(format!("encode JSON output: {err}")))?,
        )
    } else {
        Cow::Borrowed(human.as_ref())
    };
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(rendered.as_bytes())
        .map_err(stdout_error)?;
    if !rendered.ends_with('\n') {
        stdout.write_all(b"\n").map_err(stdout_error)?;
    }
    stdout.flush().map_err(stdout_error)
}

fn stdout_error(err: io::Error) -> CliError {
    CliError::Operation(format!("write stdout: {err}"))
}

pub fn status_human(status: &DaemonStatus) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "daemon: {} profile {} pid {}",
        status.server_version, status.profile, status.pid
    ));
    lines.push(format!(
        "session: {}",
        process_state_label(&status.session.state)
    ));
    if let Some(metadata) = &status.session.metadata {
        lines.push(format!(
            "node: {}/{} ({}:{})",
            metadata.source, metadata.node_name, metadata.node_address, metadata.node_port
        ));
        lines.push(format!("backend: {}", metadata.backend));
        lines.push(format!("strategy: {}", metadata.strategy));
    } else {
        lines.push("node: none".to_string());
    }
    if let Some(health) = &status.session.health {
        let state = if health.healthy {
            "healthy"
        } else {
            "unhealthy"
        };
        match health.detail.as_deref() {
            Some(detail) if !detail.is_empty() => {
                lines.push(format!("health: {state} ({detail})"));
            }
            _ => lines.push(format!("health: {state}")),
        }
    }
    match &status.recovery {
        RecoveryState::Clean => lines.push("recovery: clean".to_string()),
        RecoveryState::Pending { kind, .. } => {
            lines.push(format!("recovery: pending ({})", recovery_kind_label(kind)));
        }
    }
    lines.join("\n")
}

fn process_state_label(state: &ProcessState) -> String {
    match state {
        ProcessState::Stopped => "stopped".to_string(),
        ProcessState::Starting => "starting".to_string(),
        ProcessState::Running => "running".to_string(),
        ProcessState::Stopping => "stopping".to_string(),
        ProcessState::Error { message } => format!("error ({message})"),
    }
}

fn recovery_kind_label(kind: &RecoveryKind) -> &'static str {
    match kind {
        RecoveryKind::Tun => "tun",
        RecoveryKind::AntiDpi => "anti_dpi",
        RecoveryKind::Import => "import",
    }
}

pub fn redact_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(relative) = text[cursor..].find("://") {
        let separator = cursor + relative;
        let Some(start) = scheme_start(text, separator) else {
            let start = malformed_token_start(text, separator).max(cursor);
            let end = url_end(text, separator + 3);
            out.push_str(&text[cursor..start]);
            out.push_str(&redact_url(&text[start..end]));
            cursor = end;
            continue;
        };
        out.push_str(&text[cursor..start]);
        let end = url_end(text, separator + 3);
        out.push_str(&redact_url(&text[start..end]));
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

fn scheme_start(text: &str, separator: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut start = separator;
    while start > 0 {
        let byte = bytes[start - 1];
        if byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.') {
            start -= 1;
        } else {
            break;
        }
    }
    if start == separator || !bytes[start].is_ascii_alphabetic() {
        return None;
    }
    Some(start)
}

fn malformed_token_start(text: &str, separator: usize) -> usize {
    let mut start = separator;
    for (index, ch) in text[..separator].char_indices().rev() {
        let boundary = ch.is_whitespace()
            || matches!(
                ch,
                '"' | '\''
                    | '`'
                    | '<'
                    | '>'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | ','
                    | ';'
                    | ':'
                    | '='
            );
        if boundary {
            break;
        }
        start = index;
    }
    start
}

fn url_end(text: &str, from: usize) -> usize {
    let bytes = text.as_bytes();
    let mut end = from;
    while end < bytes.len() {
        let byte = bytes[end];
        if byte.is_ascii_whitespace() || matches!(byte, b'"' | b'`' | b'<' | b'>') {
            break;
        }
        end += 1;
    }
    while end > from
        && matches!(
            bytes[end - 1],
            b')' | b'\'' | b',' | b'.' | b';' | b']' | b'}'
        )
    {
        end -= 1;
    }
    end
}

fn is_http_scheme(scheme: &str) -> bool {
    let ascii = scheme.trim_start_matches(|ch: char| !ch.is_ascii());
    matches!(ascii.to_ascii_lowercase().as_str(), "http" | "https")
}

fn redact_url(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let scheme = &url[..scheme_end];
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let suffix = &rest[authority_end..];
    let has_userinfo = authority.contains('@');
    let host_port = match authority.rfind('@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    let host_port = host_port.trim_end_matches(['.', ',', ';']);
    let is_http = is_http_scheme(scheme);
    if !is_http && !has_userinfo {
        return format!("{scheme}://<redacted>");
    }
    if host_port.is_empty() {
        return format!("{scheme}://<redacted>");
    }
    if suffix.is_empty() && !has_userinfo {
        return format!("{scheme}://{host_port}");
    }
    if suffix.is_empty() {
        format!("{scheme}://{host_port}")
    } else {
        format!("{scheme}://{host_port}/…")
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    use std::path::PathBuf;

    use serde_json::json;
    use v2ray_rs_protocol::ErrorBody;

    use super::*;

    fn remote(code: ErrorCode) -> CliError {
        CliError::Client(ClientError::Protocol(ProtocolError::Remote(
            ErrorBody::new(code, "remote failure", json!(null)),
        )))
    }

    fn unreachable(kind: ErrorKind) -> CliError {
        CliError::Client(ClientError::Unreachable {
            path: PathBuf::from("/tmp/v2ray-rsd.sock"),
            source: io::Error::from(kind),
        })
    }

    #[test]
    fn exit_code_matrix_matches_the_cli_contract() {
        let cases = [
            (CliError::Usage("bad args".into()), 2),
            (CliError::Operation("failed".into()), 1),
            (unreachable(ErrorKind::NotFound), 3),
            (unreachable(ErrorKind::ConnectionRefused), 3),
            (unreachable(ErrorKind::PermissionDenied), 4),
            (unreachable(ErrorKind::Other), 1),
            (
                CliError::Client(ClientError::Unauthorized {
                    path: PathBuf::from("/tmp/v2ray-rsd.sock"),
                    reason: "denied".into(),
                }),
                4,
            ),
            (
                CliError::Client(ClientError::Timeout {
                    method: "daemon_status".into(),
                    secs: 10,
                }),
                1,
            ),
            (remote(ErrorCode::VersionMismatch), 4),
            (remote(ErrorCode::Unauthorized), 4),
            (remote(ErrorCode::UnknownMethod), 4),
            (remote(ErrorCode::ValidationFailed), 2),
            (remote(ErrorCode::PayloadTooLarge), 2),
            (remote(ErrorCode::SettingsConflict), 1),
            (remote(ErrorCode::RecoveryPending), 1),
            (remote(ErrorCode::Internal), 1),
            (
                CliError::Client(ClientError::Protocol(ProtocolError::UnexpectedEof)),
                1,
            ),
            (
                CliError::Client(ClientError::Protocol(ProtocolError::Io(io::Error::from(
                    ErrorKind::Other,
                )))),
                1,
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(exit_code_for(&error), expected, "error: {error}");
        }
    }

    #[test]
    fn actionable_errors_name_socket_and_recovery_hint() {
        let missing = unreachable(ErrorKind::NotFound).to_string();
        assert!(missing.contains("/tmp/v2ray-rsd.sock"));
        assert!(missing.contains("start v2ray-rsd"));
        let denied = unreachable(ErrorKind::PermissionDenied).to_string();
        assert!(denied.contains("v2ray-rs group"));
        assert!(denied.contains("--socket"));
    }

    #[test]
    fn redact_text_hides_url_userinfo_and_path_tokens() {
        let uuid = "11111111-1111-4111-8111-111111111111";
        let input = format!(
            "fetch failed for https://{uuid}@sub.example.com:8443/api/v1/sub?token=super-secret#frag and `vless://{uuid}@node.example.net:443?security=real#label`"
        );
        let output = redact_text(&input);
        assert!(output.contains("fetch failed for"));
        assert!(output.contains("https://sub.example.com:8443/…"));
        assert!(output.contains("vless://node.example.net:443/…"));
        assert!(!output.contains(uuid));
        assert!(!output.contains("super-secret"));
        assert!(!output.contains("/api/v1"));
        assert!(!output.contains("security=real"));
        assert!(!output.contains("#frag"));
        assert!(!output.contains("#label"));
    }

    #[test]
    fn redact_text_masks_malformed_scheme_prefixes() {
        let uuid = "11111111-1111-4111-8111-111111111111";

        let zero_width = redact_text(&format!(
            "fetch failed for \u{200b}https://{uuid}@sub.example.com:8443/api/v1/sub?token=super-secret#frag"
        ));
        assert!(zero_width.contains("sub.example.com:8443"));
        assert!(!zero_width.contains(uuid));
        assert!(!zero_width.contains("super-secret"));
        assert!(!zero_width.contains("/api/v1"));

        let non_ascii = redact_text(&format!(
            "схема://{uuid}@node.example.net:443?security=real#label"
        ));
        assert!(non_ascii.contains("node.example.net:443"));
        assert!(!non_ascii.contains(uuid));
        assert!(!non_ascii.contains("security=real"));
        assert!(!non_ascii.contains("#label"));

        let malformed_opaque = redact_text(&format!(
            "x\u{200b}vless://{uuid}@node.example.net:443?security=real#label"
        ));
        assert!(malformed_opaque.contains("node.example.net:443"));
        assert!(!malformed_opaque.contains(uuid));
        assert!(!malformed_opaque.contains("security=real"));

        let mixed = redact_text(&format!(
            "\u{200b}vless://{uuid}@a.example/x https://{uuid}@b.example/path"
        ));
        assert!(mixed.contains("a.example"));
        assert!(mixed.contains("https://b.example/…"));
        assert!(!mixed.contains(uuid));
    }

    #[test]
    fn redact_text_keeps_plain_text_and_bare_hosts() {
        assert_eq!(redact_text("plain message"), "plain message");
        assert_eq!(
            redact_text("daemon at https://example.com is fine"),
            "daemon at https://example.com is fine"
        );
        assert_eq!(
            redact_text("see (https://example.com/path)"),
            "see (https://example.com/…)"
        );
        assert_eq!(redact_text("ss://YWJjZGVm#node"), "ss://<redacted>");
    }

    #[test]
    fn redact_text_masks_backslash_only_path_secrets() {
        let uuid = "11111111-1111-4111-8111-111111111111";
        let http = redact_text(
            "fetch failed for https://sub.example.com:8443\\api\\v1\\sub?token=super-secret",
        );
        assert!(http.contains("https://sub.example.com:8443/…"));
        assert!(!http.contains("api"));
        assert!(!http.contains("super-secret"));

        let opaque = redact_text(&format!(
            "node vless://{uuid}@node.example.net:443\\path?security=real#label"
        ));
        assert!(opaque.contains("vless://node.example.net:443/…"));
        assert!(!opaque.contains(uuid));
        assert!(!opaque.contains("security=real"));
        assert!(!opaque.contains("label"));
    }

    #[test]
    fn redact_text_masks_suffixes_after_url_punctuation() {
        let input = "fetch https://sub.example.com/it's(path)?token=super-secret#frag done";
        let output = redact_text(input);
        assert!(output.contains("https://sub.example.com/…"));
        assert!(!output.contains("super-secret"));
        assert!(!output.contains("frag"));
        assert!(!output.contains("token"));

        let wrapped = redact_text("see (https://example.com/path) and 'https://example.com/path'");
        assert_eq!(
            wrapped,
            "see (https://example.com/…) and 'https://example.com/…'"
        );

        let opaque = format!(
            "node vless://{uuid}@node.example.net:443?security=real#label's-token",
            uuid = "11111111-1111-4111-8111-111111111111"
        );
        let redacted = redact_text(&opaque);
        assert!(redacted.contains("vless://node.example.net:443/…"));
        assert!(!redacted.contains("11111111-1111-4111-8111-111111111111"));
        assert!(!redacted.contains("security=real"));
        assert!(!redacted.contains("label's-token"));
    }
}
