use std::collections::VecDeque;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;
use v2ray_rs_core::persistence::{DAEMON_SOCKET_FILE, RuntimeMode, SYSTEM_SOCKET_PARENT_DIR};

use crate::error::{ErrorBody, ErrorCode, ProtocolError};
use crate::frame::{Frame, FrameReader, LogBatch, Method, RawFrame, Request, Response};
use crate::snapshot::{SnapshotAssembler, SnapshotPart, WorkspaceSnapshot};
use crate::types::{
    Event, ExpectedIdentity, HelloRequest, HelloResponse, SubscribeResult, verify_identity,
};

pub async fn connect(socket: &Path) -> Result<ClientConnection<UnixStream>, ProtocolError> {
    let stream = UnixStream::connect(socket).await?;
    Ok(ClientConnection::new(stream))
}

pub async fn hello<S: AsyncRead + AsyncWrite + Unpin>(
    connection: &mut ClientConnection<S>,
    request: HelloRequest,
) -> Result<HelloResponse, ProtocolError> {
    connection.hello(request).await
}

pub async fn call<S: AsyncRead + AsyncWrite + Unpin>(
    connection: &mut ClientConnection<S>,
    method: Method,
) -> Result<Response, ProtocolError> {
    connection.call(method).await
}

pub async fn read_event<S: AsyncRead + AsyncWrite + Unpin>(
    connection: &mut ClientConnection<S>,
) -> Result<Event, ProtocolError> {
    connection.read_event().await
}

pub async fn read_log<S: AsyncRead + AsyncWrite + Unpin>(
    connection: &mut ClientConnection<S>,
) -> Result<LogBatch, ProtocolError> {
    connection.read_log().await
}

const MAX_BUFFERED_EVENTS: usize = 256;
const MAX_BUFFERED_LOGS: usize = 64;

#[expect(
    clippy::large_enum_variant,
    reason = "buffered wire values stay inline to avoid an allocation per queued frame"
)]
enum QueuedFrame {
    Event(Event),
    Log(LogBatch),
}

#[derive(Clone)]
enum TerminalError {
    MalformedFrame(String),
    PayloadTooLarge { limit: usize },
}

impl TerminalError {
    fn to_protocol_error(&self) -> ProtocolError {
        match self {
            Self::MalformedFrame(reason) => ProtocolError::MalformedFrame(reason.clone()),
            Self::PayloadTooLarge { limit } => ProtocolError::PayloadTooLarge { limit: *limit },
        }
    }
}

pub struct ClientConnection<S = UnixStream> {
    reader: FrameReader<S>,
    queued: VecDeque<QueuedFrame>,
    pending_log_dropped: u64,
    desync: Option<TerminalError>,
    next_id: u64,
}

impl<S> ClientConnection<S> {
    pub fn new(stream: S) -> Self {
        Self {
            reader: FrameReader::new(stream),
            queued: VecDeque::new(),
            pending_log_dropped: 0,
            desync: None,
            next_id: 1,
        }
    }

    pub fn from_parts(reader: FrameReader<S>) -> Self {
        Self {
            reader,
            queued: VecDeque::new(),
            pending_log_dropped: 0,
            desync: None,
            next_id: 1,
        }
    }

    pub fn get_ref(&self) -> &S {
        self.reader.get_ref()
    }

    pub fn get_mut(&mut self) -> &mut S {
        self.reader.get_mut()
    }

    pub fn into_inner(self) -> S {
        self.reader.into_inner()
    }

    pub fn take_dropped_logs(&mut self) -> u64 {
        std::mem::take(&mut self.pending_log_dropped)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> ClientConnection<S> {
    async fn send_frame(&mut self, frame: &Frame) -> Result<(), ProtocolError> {
        self.check_desync()?;
        let bytes = crate::frame::encode_frame(frame)?;
        self.reader.get_mut().write_all(&bytes).await?;
        self.reader.get_mut().flush().await?;
        Ok(())
    }

    pub async fn send_request(&mut self, request: Request) -> Result<(), ProtocolError> {
        self.send_frame(&Frame::Request(request)).await
    }

    fn check_desync(&self) -> Result<(), ProtocolError> {
        match &self.desync {
            Some(error) => Err(error.to_protocol_error()),
            None => Ok(()),
        }
    }

    fn record_terminal(&mut self, error: TerminalError) -> ProtocolError {
        if self.desync.is_none() {
            self.desync = Some(error);
        }
        self.desync
            .as_ref()
            .expect("terminal error is recorded")
            .to_protocol_error()
    }

    fn desync(&mut self, reason: impl Into<String>) -> ProtocolError {
        self.record_terminal(TerminalError::MalformedFrame(reason.into()))
    }

    fn mark_unusable(&mut self, reason: impl Into<String>) {
        let _ = self.desync(reason);
    }

    fn record_read_error(&mut self, error: ProtocolError) -> ProtocolError {
        match error {
            ProtocolError::PayloadTooLarge { limit } => {
                self.record_terminal(TerminalError::PayloadTooLarge { limit })
            }
            other => other,
        }
    }

    async fn read_raw_terminal(&mut self) -> Result<Option<RawFrame>, ProtocolError> {
        self.check_desync()?;
        match self.reader.read_raw().await {
            Ok(raw) => Ok(raw),
            Err(error) => Err(self.record_read_error(error)),
        }
    }

    fn queued_events(&self) -> usize {
        self.queued
            .iter()
            .filter(|frame| matches!(frame, QueuedFrame::Event(_)))
            .count()
    }

    fn queued_logs(&self) -> usize {
        self.queued
            .iter()
            .filter(|frame| matches!(frame, QueuedFrame::Log(_)))
            .count()
    }

    fn queue_event(&mut self, event: Event) -> Result<(), ProtocolError> {
        if self.queued_events() >= MAX_BUFFERED_EVENTS {
            return Err(self.desync(format!(
                "event buffer overflowed {MAX_BUFFERED_EVENTS} pending events while draining another lane"
            )));
        }
        self.queued.push_back(QueuedFrame::Event(event));
        Ok(())
    }

    fn queue_log(&mut self, batch: LogBatch) {
        while self.queued_logs() >= MAX_BUFFERED_LOGS {
            let Some(index) = self
                .queued
                .iter()
                .position(|frame| matches!(frame, QueuedFrame::Log(_)))
            else {
                break;
            };
            if let Some(QueuedFrame::Log(evicted)) = self.queued.remove(index) {
                self.pending_log_dropped = self
                    .pending_log_dropped
                    .saturating_add(evicted.lines.len() as u64);
                self.pending_log_dropped = self.pending_log_dropped.saturating_add(evicted.dropped);
            }
        }
        self.queued.push_back(QueuedFrame::Log(batch));
    }

    fn take_log_batch(&mut self, mut batch: LogBatch) -> LogBatch {
        if self.pending_log_dropped > 0 {
            batch.dropped = batch.dropped.saturating_add(self.pending_log_dropped);
            self.pending_log_dropped = 0;
        }
        batch
    }

    fn take_queued_event(&mut self) -> Option<Event> {
        let index = self
            .queued
            .iter()
            .position(|frame| matches!(frame, QueuedFrame::Event(_)))?;
        match self.queued.remove(index) {
            Some(QueuedFrame::Event(event)) => Some(event),
            _ => None,
        }
    }

    fn take_queued_log(&mut self) -> Option<LogBatch> {
        let index = self
            .queued
            .iter()
            .position(|frame| matches!(frame, QueuedFrame::Log(_)))?;
        match self.queued.remove(index) {
            Some(QueuedFrame::Log(batch)) => Some(self.take_log_batch(batch)),
            _ => None,
        }
    }

    fn stash(&mut self, raw: RawFrame) -> Result<Option<Response>, ProtocolError> {
        match raw {
            RawFrame::Response(response) => Ok(Some(response)),
            RawFrame::Event(event) => {
                self.queue_event(event)?;
                Ok(None)
            }
            RawFrame::Log(batch) => {
                self.queue_log(batch);
                Ok(None)
            }
            RawFrame::Request(_) => Err(ProtocolError::MalformedFrame(
                "server sent a request frame".into(),
            )),
        }
    }

    async fn read_until_response(&mut self, id: u64) -> Result<Response, ProtocolError> {
        loop {
            let Some(raw) = self.read_raw_terminal().await? else {
                return Err(ProtocolError::UnexpectedEof);
            };
            if let Some(response) = self.stash(raw)? {
                if response.id != id {
                    return Err(ProtocolError::MalformedResponse(format!(
                        "response id {} does not match request id {id}",
                        response.id
                    )));
                }
                return Ok(response);
            }
        }
    }

    pub async fn hello(&mut self, request: HelloRequest) -> Result<HelloResponse, ProtocolError> {
        let offered_version = request.protocol_version;
        let id = self.next_id;
        self.next_id += 1;
        let request = Request::new(id, Method::Hello(request));
        self.send_request(request).await?;
        let response = self.read_until_response(id).await?;
        let hello = response.decode::<HelloResponse>("hello")?;
        if hello.protocol_version != offered_version
            || hello.protocol_version != crate::PROTOCOL_VERSION
        {
            return Err(ProtocolError::Remote(ErrorBody::version_mismatch()));
        }
        Ok(hello)
    }

    pub async fn call(&mut self, method: Method) -> Result<Response, ProtocolError> {
        let method_name = method.name();
        let id = self.next_id;
        self.next_id += 1;
        let request = Request::new(id, method);
        self.send_request(request).await?;
        let response = self.read_until_response(id).await?;
        if let Some(returned) = response.method.as_deref()
            && returned != method_name
        {
            return Err(ProtocolError::MethodMismatch {
                expected: method_name.to_string(),
                got: Some(returned.to_string()),
            });
        }
        Ok(response)
    }

    pub async fn read_event(&mut self) -> Result<Event, ProtocolError> {
        self.check_desync()?;
        if let Some(event) = self.take_queued_event() {
            return Ok(event);
        }
        loop {
            let Some(raw) = self.read_raw_terminal().await? else {
                return Err(ProtocolError::UnexpectedEof);
            };
            match raw {
                RawFrame::Event(event) => return Ok(event),
                RawFrame::Log(batch) => self.queue_log(batch),
                RawFrame::Response(_) => {
                    return Err(ProtocolError::MalformedFrame(
                        "unexpected response while waiting for an event".into(),
                    ));
                }
                RawFrame::Request(_) => {
                    return Err(ProtocolError::MalformedFrame(
                        "server sent a request frame".into(),
                    ));
                }
            }
        }
    }

    pub async fn read_log(&mut self) -> Result<LogBatch, ProtocolError> {
        self.check_desync()?;
        if let Some(batch) = self.take_queued_log() {
            return Ok(batch);
        }
        loop {
            let Some(raw) = self.read_raw_terminal().await? else {
                return Err(ProtocolError::UnexpectedEof);
            };
            match raw {
                RawFrame::Log(batch) => return Ok(self.take_log_batch(batch)),
                RawFrame::Event(event) => self.queue_event(event)?,
                RawFrame::Response(_) => {
                    return Err(ProtocolError::MalformedFrame(
                        "unexpected response while waiting for logs".into(),
                    ));
                }
                RawFrame::Request(_) => {
                    return Err(ProtocolError::MalformedFrame(
                        "server sent a request frame".into(),
                    ));
                }
            }
        }
    }

    pub async fn read_raw(&mut self) -> Result<Option<RawFrame>, ProtocolError> {
        self.check_desync()?;
        match self.queued.pop_front() {
            Some(QueuedFrame::Event(event)) => Ok(Some(RawFrame::Event(event))),
            Some(QueuedFrame::Log(batch)) => Ok(Some(RawFrame::Log(self.take_log_batch(batch)))),
            None => self.read_raw_terminal().await,
        }
    }

    fn discard_stale_snapshot_events(&mut self) {
        self.queued.retain(|frame| {
            !matches!(
                frame,
                QueuedFrame::Event(Event::SnapshotPart { .. })
                    | QueuedFrame::Event(Event::SnapshotCommit { .. })
            )
        });
    }

    async fn subscribe_snapshot_once(
        &mut self,
        logs: bool,
    ) -> Result<WorkspaceSnapshot, ProtocolError> {
        self.discard_stale_snapshot_events();
        let method = Method::Subscribe { events: true, logs };
        let method_name = method.name();
        let id = self.next_id;
        self.next_id += 1;
        let request = Request::new(id, method);
        self.send_request(request).await?;
        let mut assembler = SnapshotAssembler::new();
        let mut response_received = false;
        let mut snapshot: Option<WorkspaceSnapshot> = None;
        while !(response_received && snapshot.is_some()) {
            let Some(raw) = self.read_raw_terminal().await? else {
                return Err(ProtocolError::UnexpectedEof);
            };
            match raw {
                RawFrame::Response(response) => {
                    if response_received {
                        return Err(ProtocolError::MalformedFrame(
                            "unexpected response while waiting for a snapshot".into(),
                        ));
                    }
                    if response.id != id {
                        return Err(ProtocolError::MalformedResponse(format!(
                            "response id {} does not match request id {id}",
                            response.id
                        )));
                    }
                    response.decode::<SubscribeResult>(method_name)?;
                    response_received = true;
                }
                RawFrame::Event(Event::SnapshotPart {
                    revision,
                    part_index,
                    part_count,
                    body,
                }) => {
                    assembler.push_part(SnapshotPart {
                        revision,
                        part_index,
                        part_count,
                        body,
                    })?;
                }
                RawFrame::Event(Event::SnapshotCommit { revision }) => {
                    if let Some(completed) = assembler.commit(revision)? {
                        snapshot = Some(completed);
                    }
                }
                RawFrame::Event(event) => self.queue_event(event)?,
                RawFrame::Log(batch) => self.queue_log(batch),
                RawFrame::Request(_) => {
                    return Err(ProtocolError::MalformedFrame(
                        "server sent a request frame".into(),
                    ));
                }
            }
        }
        Ok(snapshot.expect("snapshot is assembled"))
    }
}

pub const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(10);
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum ClientError {
    Unreachable {
        path: PathBuf,
        source: std::io::Error,
    },
    Unauthorized {
        path: PathBuf,
        reason: String,
    },
    Protocol(ProtocolError),
    Timeout {
        method: String,
        secs: u64,
    },
}

impl From<ProtocolError> for ClientError {
    fn from(error: ProtocolError) -> Self {
        Self::Protocol(error)
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable { path, source } => {
                write!(
                    f,
                    "cannot reach daemon socket `{}`: {source}",
                    path.display()
                )
            }
            Self::Unauthorized { path, reason } => {
                write!(
                    f,
                    "daemon rejected authorization at `{}`: {reason}",
                    path.display()
                )
            }
            Self::Protocol(error) => write!(f, "{error}"),
            Self::Timeout { method, secs } => write!(f, "{method} timed out after {secs}s"),
        }
    }
}

impl std::error::Error for ClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unreachable { source, .. } => Some(source),
            Self::Protocol(error) => Some(error),
            Self::Unauthorized { .. } | Self::Timeout { .. } => None,
        }
    }
}

pub struct DaemonClient {
    connection: ClientConnection<UnixStream>,
    socket: PathBuf,
}

impl DaemonClient {
    pub async fn connect(socket: &Path, expected: &ExpectedIdentity) -> Result<Self, ClientError> {
        let attempt = async {
            let stream =
                UnixStream::connect(socket)
                    .await
                    .map_err(|source| ClientError::Unreachable {
                        path: socket.to_path_buf(),
                        source,
                    })?;
            let mut connection = ClientConnection::new(stream);
            let request =
                HelloRequest::new("v2ray-rs-client", vec!["events".into(), "logs".into()]);
            let hello = connection
                .hello(request)
                .await
                .map_err(|error| hello_failure(socket, error))?;
            verify_peer_uid(socket, connection.get_ref(), &hello, expected)?;
            verify_identity(&hello, expected)?;
            Ok(Self {
                connection,
                socket: socket.to_path_buf(),
            })
        };
        match tokio::time::timeout(HELLO_TIMEOUT, attempt).await {
            Ok(result) => result,
            Err(_) => Err(ClientError::Timeout {
                method: "hello".into(),
                secs: HELLO_TIMEOUT.as_secs(),
            }),
        }
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub async fn call<T: DeserializeOwned>(&mut self, method: Method) -> Result<T, ClientError> {
        self.call_with_timeout(method, DEFAULT_RPC_TIMEOUT).await
    }

    pub async fn call_with_timeout<T: DeserializeOwned>(
        &mut self,
        method: Method,
        timeout_duration: Duration,
    ) -> Result<T, ClientError> {
        let method_name = method.name();
        let response =
            match tokio::time::timeout(timeout_duration, self.connection.call(method)).await {
                Ok(Ok(response)) => response,
                Ok(Err(error)) => return Err(self.boundary_error(method_name, error)),
                Err(_) => {
                    self.connection.mark_unusable(format!(
                        "connection is unusable after `{method_name}` timed out after {}s",
                        timeout_duration.as_secs()
                    ));
                    return Err(ClientError::Timeout {
                        method: method_name.to_string(),
                        secs: timeout_duration.as_secs(),
                    });
                }
            };
        response
            .decode::<T>(method_name)
            .map_err(|error| self.boundary_error(method_name, error))
    }

    pub async fn subscribe(
        &mut self,
        events: bool,
        logs: bool,
    ) -> Result<SubscribeResult, ClientError> {
        self.call(Method::Subscribe { events, logs }).await
    }

    pub async fn subscribe_snapshot(
        &mut self,
        timeout_duration: Duration,
    ) -> Result<WorkspaceSnapshot, ClientError> {
        self.subscribe_workspace(true, false, timeout_duration)
            .await
            .map(|snapshot| snapshot.expect("event subscription assembles a snapshot"))
    }

    pub async fn subscribe_workspace(
        &mut self,
        events: bool,
        logs: bool,
        timeout_duration: Duration,
    ) -> Result<Option<WorkspaceSnapshot>, ClientError> {
        if !events {
            self.call_with_timeout::<SubscribeResult>(
                Method::Subscribe { events, logs },
                timeout_duration,
            )
            .await?;
            return Ok(None);
        }
        let method_name = Method::Subscribe { events, logs }.name();
        match tokio::time::timeout(
            timeout_duration,
            self.connection.subscribe_snapshot_once(logs),
        )
        .await
        {
            Ok(result) => result
                .map(Some)
                .map_err(|error| self.boundary_error(method_name, error)),
            Err(_) => {
                self.connection.mark_unusable(format!(
                    "connection is unusable after `{method_name}` timed out after {}s",
                    timeout_duration.as_secs()
                ));
                Err(ClientError::Timeout {
                    method: method_name.to_string(),
                    secs: timeout_duration.as_secs(),
                })
            }
        }
    }

    pub async fn read_raw(&mut self) -> Result<Option<RawFrame>, ClientError> {
        let result = self.connection.read_raw().await;
        result.map_err(|error| self.boundary_error("read_raw", error))
    }

    pub async fn next_event(&mut self) -> Result<Event, ClientError> {
        let result = self.connection.read_event().await;
        result.map_err(|error| self.boundary_error("read_event", error))
    }

    pub async fn next_log(&mut self) -> Result<LogBatch, ClientError> {
        let result = self.connection.read_log().await;
        result.map_err(|error| self.boundary_error("read_log", error))
    }

    pub fn take_dropped_logs(&mut self) -> u64 {
        self.connection.take_dropped_logs()
    }

    fn boundary_error(&mut self, method_name: &str, error: ProtocolError) -> ClientError {
        if !matches!(error, ProtocolError::Remote(_)) {
            self.connection.mark_unusable(format!(
                "connection is unusable after `{method_name}` failed: {error}"
            ));
        }
        ClientError::Protocol(error)
    }
}

fn unauthorized(socket: &Path, reason: impl Into<String>) -> ClientError {
    ClientError::Unauthorized {
        path: socket.to_path_buf(),
        reason: reason.into(),
    }
}

fn verify_peer_uid(
    socket: &Path,
    stream: &UnixStream,
    hello: &HelloResponse,
    expected: &ExpectedIdentity,
) -> Result<(), ClientError> {
    let cred = stream
        .peer_cred()
        .map_err(|error| unauthorized(socket, format!("cannot read peer credentials: {error}")))?;
    let peer_uid = cred.uid();
    if peer_uid != hello.daemon_uid {
        return Err(unauthorized(
            socket,
            format!(
                "daemon declared uid {} but socket peer uid is {peer_uid}",
                hello.daemon_uid
            ),
        ));
    }
    match expected.runtime_mode {
        RuntimeMode::User => {
            // SAFETY: geteuid has no preconditions and leaves caller credentials unchanged.
            let caller_uid = unsafe { libc::geteuid() };
            if peer_uid != caller_uid {
                return Err(unauthorized(
                    socket,
                    format!(
                        "daemon uid {peer_uid} does not match effective caller uid {caller_uid}"
                    ),
                ));
            }
            Ok(())
        }
        RuntimeMode::System => {
            if peer_uid == 0 {
                return Ok(());
            }
            verify_nonroot_system_socket(socket, peer_uid)
                .map_err(|reason| unauthorized(socket, reason))
        }
    }
}

fn verify_nonroot_system_socket(socket: &Path, peer_uid: u32) -> Result<(), String> {
    let standard = Path::new(SYSTEM_SOCKET_PARENT_DIR).join(DAEMON_SOCKET_FILE);
    if socket != standard {
        return Err(format!(
            "non-root system daemon is only trusted at `{}`",
            standard.display()
        ));
    }
    let socket_meta = std::fs::symlink_metadata(socket)
        .map_err(|error| format!("cannot stat daemon socket `{}`: {error}", socket.display()))?;
    if !socket_meta.file_type().is_socket() {
        return Err(format!("`{}` is not a Unix socket", socket.display()));
    }
    if socket_meta.uid() != peer_uid {
        return Err(format!(
            "daemon socket `{}` is owned by uid {} but peer uid is {peer_uid}",
            socket.display(),
            socket_meta.uid()
        ));
    }
    let run = Path::new("/run");
    let run_meta = std::fs::symlink_metadata(run)
        .map_err(|error| format!("cannot stat `{}`: {error}", run.display()))?;
    if !run_meta.file_type().is_dir() {
        return Err(format!("`{}` is not a real directory", run.display()));
    }
    if run_meta.uid() != 0 {
        return Err(format!("`{}` is not owned by root", run.display()));
    }
    if run_meta.mode() & 0o022 != 0 {
        return Err(format!(
            "`{}` is writable by group or others",
            run.display()
        ));
    }
    let service_dir = Path::new(SYSTEM_SOCKET_PARENT_DIR);
    let dir_meta = std::fs::symlink_metadata(service_dir)
        .map_err(|error| format!("cannot stat `{}`: {error}", service_dir.display()))?;
    if !dir_meta.file_type().is_dir() {
        return Err(format!(
            "`{}` is not a real directory",
            service_dir.display()
        ));
    }
    if dir_meta.uid() != 0 && dir_meta.uid() != peer_uid {
        return Err(format!(
            "`{}` is owned by uid {} but must be owned by root or peer uid {peer_uid}",
            service_dir.display(),
            dir_meta.uid()
        ));
    }
    if dir_meta.mode() & 0o022 != 0 {
        return Err(format!(
            "`{}` is writable by group or others",
            service_dir.display()
        ));
    }
    Ok(())
}

fn hello_failure(socket: &Path, error: ProtocolError) -> ClientError {
    match error {
        ProtocolError::Remote(body)
            if matches!(
                body.code,
                ErrorCode::VersionMismatch | ErrorCode::Unauthorized
            ) =>
        {
            ClientError::Unauthorized {
                path: socket.to_path_buf(),
                reason: body.message,
            }
        }
        ProtocolError::UnexpectedEof => ClientError::Unauthorized {
            path: socket.to_path_buf(),
            reason: "daemon closed the connection before the hello response".into(),
        },
        ProtocolError::Io(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
            ) =>
        {
            ClientError::Unauthorized {
                path: socket.to_path_buf(),
                reason: "daemon closed the connection before the hello response".into(),
            }
        }
        other => ClientError::Protocol(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    #[test]
    fn hello_failure_maps_early_peer_close_io_errors_to_unauthorized() {
        for kind in [ErrorKind::BrokenPipe, ErrorKind::ConnectionReset] {
            let error = hello_failure(
                Path::new("/tmp/test.sock"),
                ProtocolError::Io(std::io::Error::from(kind)),
            );
            assert!(matches!(error, ClientError::Unauthorized { .. }));
        }
        let other = hello_failure(
            Path::new("/tmp/test.sock"),
            ProtocolError::Io(std::io::Error::from(ErrorKind::PermissionDenied)),
        );
        assert!(matches!(other, ClientError::Protocol(ProtocolError::Io(_))));
    }
}
