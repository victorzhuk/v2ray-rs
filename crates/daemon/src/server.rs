use std::collections::VecDeque;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Semaphore, broadcast, mpsc, watch};
use tokio::task::JoinSet;
use v2ray_rs_protocol::{
    ErrorBody, Event, Frame, FrameReader, FrameWriter, LogBatch, Method, RawFrame, Response,
    ShutdownReason, Success,
};

use crate::controller::{ControlMessage, Controller, LogSubscription};
use crate::paths;
use crate::peer_auth::{PeerAuthorizer, PeerCreds, peer_creds};
use crate::rpc;

const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const COMMAND_CAPACITY: usize = 64;
const MAX_CONNECTIONS: usize = 64;
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

pub struct BoundListener {
    pub listener: UnixListener,
    pub socket_path: PathBuf,
    pub dev: u64,
    pub ino: u64,
}

impl Drop for BoundListener {
    fn drop(&mut self) {
        remove_owned_socket(&self.socket_path, self.dev, self.ino);
    }
}

pub enum StreamCmd {
    Reply(Response),
    Snapshot(Vec<Event>),
    Configure {
        events: bool,
        logs: bool,
        control_rx: Option<broadcast::Receiver<ControlMessage>>,
        log_subscription: Option<Arc<LogSubscription>>,
        initial_events: Option<Vec<Event>>,
    },
    Close,
}

#[derive(Clone)]
pub struct ConnectionHandle {
    pub peer_uid: u32,
    cmd_tx: mpsc::Sender<StreamCmd>,
    events: Arc<AtomicBool>,
}

impl ConnectionHandle {
    pub async fn send_response(&self, response: Response) -> Result<(), String> {
        self.cmd_tx
            .send(StreamCmd::Reply(response))
            .await
            .map_err(|_| "connection writer closed".to_string())
    }

    pub fn events_enabled(&self) -> bool {
        self.events.load(Ordering::SeqCst)
    }

    pub async fn send_snapshot(&self, events: Vec<Event>) -> Result<(), String> {
        self.cmd_tx
            .send(StreamCmd::Snapshot(events))
            .await
            .map_err(|_| "connection writer closed".to_string())
    }

    pub async fn configure(
        &self,
        events: bool,
        logs: bool,
        control_rx: Option<broadcast::Receiver<ControlMessage>>,
        log_subscription: Option<Arc<LogSubscription>>,
        initial_events: Option<Vec<Event>>,
    ) -> Result<(), String> {
        self.events.store(events, Ordering::SeqCst);
        self.cmd_tx
            .send(StreamCmd::Configure {
                events,
                logs,
                control_rx,
                log_subscription,
                initial_events,
            })
            .await
            .map_err(|_| "connection writer closed".to_string())
    }
}

pub async fn bind(
    socket: &Path,
    auth: &dyn PeerAuthorizer,
    system: bool,
) -> Result<BoundListener, String> {
    let parent = socket
        .parent()
        .ok_or_else(|| format!("socket {} has no parent directory", socket.display()))?;
    paths::verify_socket_parent(parent, system)?;

    let listener = match UnixListener::bind(socket) {
        Ok(listener) => listener,
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
            remove_stale_socket(socket)?;
            UnixListener::bind(socket).map_err(|err| format!("bind {}: {err}", socket.display()))?
        }
        Err(err) => return Err(format!("bind {}: {err}", socket.display())),
    };

    let (dev, ino) = socket_identity(socket)?;
    let bound = BoundListener {
        listener,
        socket_path: socket.to_path_buf(),
        dev,
        ino,
    };
    configure_bound_socket(&bound, auth)?;
    Ok(bound)
}

fn socket_identity(socket: &Path) -> Result<(u64, u64), String> {
    let meta = std::fs::symlink_metadata(socket)
        .map_err(|err| format!("inspect socket {}: {err}", socket.display()))?;
    if !meta.file_type().is_socket() {
        return Err(format!("socket {} is not a socket", socket.display()));
    }
    Ok((meta.dev(), meta.ino()))
}

fn verify_bound_socket_path(bound: &BoundListener) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(&bound.socket_path)
        .map_err(|err| format!("inspect socket {}: {err}", bound.socket_path.display()))?;
    if !meta.file_type().is_socket() || meta.dev() != bound.dev || meta.ino() != bound.ino {
        return Err(format!(
            "bound socket {} was replaced",
            bound.socket_path.display()
        ));
    }
    Ok(())
}

fn configure_bound_socket(bound: &BoundListener, auth: &dyn PeerAuthorizer) -> Result<(), String> {
    verify_bound_socket_path(bound)?;
    if let Some(gid) = auth.socket_gid() {
        let path = std::ffi::CString::new(bound.socket_path.as_os_str().as_encoded_bytes())
            .map_err(|_| "socket path contains NUL".to_string())?;
        let rc = unsafe { libc::chown(path.as_ptr(), u32::MAX, gid) };
        if rc != 0 {
            return Err(format!(
                "chgrp socket {} to {}: {}",
                bound.socket_path.display(),
                gid,
                std::io::Error::last_os_error()
            ));
        }
    }
    verify_bound_socket_path(bound)?;
    std::fs::set_permissions(
        &bound.socket_path,
        std::fs::Permissions::from_mode(auth.socket_mode()),
    )
    .map_err(|err| format!("chmod socket {}: {err}", bound.socket_path.display()))?;
    verify_bound_socket_path(bound)?;
    Ok(())
}

fn remove_stale_socket(socket: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(socket)
        .map_err(|err| format!("inspect existing socket {}: {err}", socket.display()))?;
    if !meta.file_type().is_socket() || meta.file_type().is_symlink() {
        return Err(format!(
            "refusing to replace non-socket path {}",
            socket.display()
        ));
    }
    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid && meta.uid() != 0 {
        return Err(format!(
            "refusing to remove socket {} owned by uid {}",
            socket.display(),
            meta.uid()
        ));
    }
    let dev = meta.dev();
    let ino = meta.ino();
    match std::os::unix::net::UnixStream::connect(socket) {
        Ok(_) => {
            return Err(format!(
                "daemon socket {} is already in use",
                socket.display()
            ));
        }
        Err(err) if err.raw_os_error() == Some(libc::ECONNREFUSED) => {}
        Err(err) => {
            return Err(format!(
                "cannot verify stale socket {}: {err}",
                socket.display()
            ));
        }
    }
    let again = std::fs::symlink_metadata(socket)
        .map_err(|err| format!("inspect stale socket {}: {err}", socket.display()))?;
    if !again.file_type().is_socket()
        || again.dev() != dev
        || again.ino() != ino
        || (again.uid() != euid && again.uid() != 0)
    {
        return Err(format!(
            "stale socket {} changed before removal",
            socket.display()
        ));
    }
    std::fs::remove_file(socket)
        .map_err(|remove| format!("remove stale socket {}: {remove}", socket.display()))
}

pub async fn serve(listener: BoundListener, controller: Controller, auth: Arc<dyn PeerAuthorizer>) {
    let mut shutdown = controller.shutdown.subscribe();
    let mut tasks = JoinSet::new();
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));

    loop {
        if shutdown.borrow().is_some() {
            break;
        }
        tokio::select! {
            biased;
            changed = shutdown.changed() => {
                if changed.is_err() || shutdown.borrow().is_some() {
                    break;
                }
            }
            accepted = listener.listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        let Ok(permit) = Arc::clone(&connections).try_acquire_owned() else {
                            log::warn!("daemon connection limit {MAX_CONNECTIONS} reached");
                            drop(stream);
                            continue;
                        };
                        let controller = controller.clone();
                        let auth = Arc::clone(&auth);
                        tasks.spawn(async move {
                            let _permit = permit;
                            handle_connection(stream, controller, auth).await;
                        });
                    }
                    Err(err) => {
                        log::warn!("accept daemon connection: {err}");
                    }
                }
            }
            Some(joined) = tasks.join_next(), if !tasks.is_empty() => {
                if let Err(err) = joined {
                    log::warn!("connection task failed: {err}");
                }
            }
        }
    }

    while tasks.join_next().await.is_some() {}
    drop(listener);
}

fn remove_owned_socket(path: &Path, dev: u64, ino: u64) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    let euid = unsafe { libc::geteuid() };
    if meta.file_type().is_socket()
        && meta.dev() == dev
        && meta.ino() == ino
        && (meta.uid() == euid || meta.uid() == 0)
        && let Err(err) = std::fs::remove_file(path)
    {
        log::warn!("remove daemon socket {}: {err}", path.display());
    }
}

async fn authorize_connection(
    stream: &UnixStream,
    auth: Arc<dyn PeerAuthorizer>,
) -> Result<PeerCreds, String> {
    let creds = peer_creds(stream)
        .await
        .map_err(|err| format!("read peer credentials: {err}"))?;
    let result = tokio::task::spawn_blocking(move || auth.authorize(&creds))
        .await
        .map_err(|err| format!("authorize peer: {err}"))?;
    match result {
        Ok(()) => Ok(creds),
        Err(reason) => Err(format!(
            "reject peer pid {} uid {}: {reason}",
            creds.pid, creds.uid
        )),
    }
}

async fn handle_connection(
    stream: UnixStream,
    controller: Controller,
    auth: Arc<dyn PeerAuthorizer>,
) {
    let creds = match tokio::time::timeout(HELLO_TIMEOUT, authorize_connection(&stream, auth)).await
    {
        Ok(Ok(creds)) => creds,
        Ok(Err(reason)) => {
            log::warn!("{reason}");
            return;
        }
        Err(_) => {
            log::debug!("closing connection before hello: authorization timed out");
            return;
        }
    };

    let (read_half, write_half) = stream.into_split();
    let (cmd_tx, cmd_rx) = mpsc::channel(COMMAND_CAPACITY);
    let events = Arc::new(AtomicBool::new(false));
    let conn = ConnectionHandle {
        peer_uid: creds.uid,
        cmd_tx: cmd_tx.clone(),
        events,
    };
    let (close_tx, close_rx) = watch::channel(false);

    let mut writer_task = tokio::spawn(writer_loop(write_half, cmd_rx));
    let mut reader_task = tokio::spawn(reader_loop(read_half, controller, conn, close_rx));

    let mut reader_done = false;
    let mut writer_done = false;
    while !reader_done || !writer_done {
        tokio::select! {
            result = &mut reader_task, if !reader_done => {
                reader_done = true;
                if let Err(err) = result {
                    log::warn!("connection reader task failed: {err}");
                }
                let _ = cmd_tx.send(StreamCmd::Close).await;
            }
            result = &mut writer_task, if !writer_done => {
                writer_done = true;
                if let Err(err) = result {
                    log::warn!("connection writer task failed: {err}");
                }
                let _ = close_tx.send(true);
            }
        }
    }
}

async fn write_encoded(
    writer: &mut FrameWriter<OwnedWriteHalf>,
    bytes: &[u8],
) -> Result<(), String> {
    let write = async {
        writer.get_mut().write_all(bytes).await?;
        writer.get_mut().flush().await
    };
    match tokio::time::timeout(WRITE_TIMEOUT, write).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err("client write timed out".to_string()),
    }
}

async fn write_frame(
    writer: &mut FrameWriter<OwnedWriteHalf>,
    frame: &Frame,
) -> Result<(), String> {
    match tokio::time::timeout(WRITE_TIMEOUT, writer.write_frame(frame)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err("client write timed out".to_string()),
    }
}

fn snapshot_revision(events: &[Event]) -> Option<u64> {
    for event in events {
        match event {
            Event::SnapshotPart { revision, .. } | Event::SnapshotCommit { revision } => {
                return Some(*revision);
            }
            _ => {}
        }
    }
    None
}

async fn write_snapshot_events(
    writer: &mut FrameWriter<OwnedWriteHalf>,
    events: Vec<Event>,
    last_snapshot_revision: &mut Option<u64>,
) -> Result<(), String> {
    let revision = snapshot_revision(&events);
    for event in events {
        write_frame(writer, &Frame::Event(event)).await?;
    }
    if let Some(revision) = revision {
        *last_snapshot_revision = Some(match *last_snapshot_revision {
            Some(last) => last.max(revision),
            None => revision,
        });
    }
    Ok(())
}

async fn recv_control(
    receiver: &mut Option<broadcast::Receiver<ControlMessage>>,
) -> Option<Result<ControlMessage, broadcast::error::RecvError>> {
    match receiver {
        Some(receiver) => Some(receiver.recv().await),
        None => std::future::pending().await,
    }
}

async fn wait_for_log(pending: bool, subscription: Option<Arc<LogSubscription>>) {
    if pending {
        return;
    }
    if let Some(subscription) = subscription {
        while !subscription.has_batches() {
            subscription.notified().await;
        }
    } else {
        std::future::pending::<()>().await;
    }
}

async fn writer_loop(write_half: OwnedWriteHalf, mut cmd_rx: mpsc::Receiver<StreamCmd>) {
    let mut writer = FrameWriter::new(write_half);
    let mut control_rx: Option<broadcast::Receiver<ControlMessage>> = None;
    let mut log_subscription: Option<Arc<LogSubscription>> = None;
    let mut pending_logs: VecDeque<LogBatch> = VecDeque::new();
    let mut last_snapshot_revision: Option<u64> = None;

    'outer: loop {
        let log_enabled = log_subscription.is_some();
        let log_pending = !pending_logs.is_empty();
        let log_wait = log_subscription.clone();
        tokio::select! {
            biased;
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(StreamCmd::Reply(response)) => {
                        let id = response.id;
                        let method = response.method.clone();
                        match v2ray_rs_protocol::encode_frame(&Frame::Response(response)) {
                            Ok(bytes) => {
                                if write_encoded(&mut writer, &bytes).await.is_err() {
                                    break;
                                }
                            }
                            Err(v2ray_rs_protocol::ProtocolError::PayloadTooLarge { limit }) => {
                                let fallback =
                                    error_response(id, method, ErrorBody::payload_too_large(limit));
                                if write_frame(&mut writer, &Frame::Response(fallback))
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(err) => {
                                log::warn!("encode daemon response: {err}");
                                break;
                            }
                        }
                    }
                    Some(StreamCmd::Snapshot(events)) => {
                        if write_snapshot_events(&mut writer, events, &mut last_snapshot_revision)
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Some(StreamCmd::Configure {
                        events,
                        logs,
                        control_rx: new_control,
                        log_subscription: new_logs,
                        initial_events,
                    }) => {
                        control_rx = if events { new_control } else { None };
                        if logs {
                            log_subscription = new_logs;
                        } else {
                            pending_logs.clear();
                            log_subscription = None;
                        }
                        log::trace!("connection subscribe events={events} logs={logs}");
                        if let Some(events) = initial_events
                            && write_snapshot_events(
                                &mut writer,
                                events,
                                &mut last_snapshot_revision,
                            )
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Some(StreamCmd::Close) | None => break,
                }
            }
            control = recv_control(&mut control_rx), if control_rx.is_some() => {
                match control {
                    Some(Ok(ControlMessage::Event(event))) => {
                        if write_frame(&mut writer, &Frame::Event(event)).await.is_err() {
                            break 'outer;
                        }
                    }
                    Some(Ok(ControlMessage::Snapshot(events))) => {
                        let revision = snapshot_revision(&events);
                        if revision
                            .zip(last_snapshot_revision)
                            .is_some_and(|(revision, last)| revision <= last)
                        {
                            continue;
                        }
                        if write_snapshot_events(&mut writer, events, &mut last_snapshot_revision)
                            .await
                            .is_err()
                        {
                            break 'outer;
                        }
                    }
                    Some(Err(broadcast::error::RecvError::Lagged(_))) => {
                        log::warn!("closing stalled event subscription");
                        break 'outer;
                    }
                    Some(Err(broadcast::error::RecvError::Closed)) | None => {
                        control_rx = None;
                    }
                }
            }
            _ = wait_for_log(log_pending, log_wait), if log_enabled => {
                if let Some(frame) = pending_logs.pop_front() {
                    if write_frame(&mut writer, &Frame::Log(frame)).await.is_err() {
                        break 'outer;
                    }
                } else if let Some(subscription) = log_subscription.as_ref()
                    && let Some(batch) = subscription.pop()
                {
                    match batch.split() {
                        Ok(frames) => pending_logs.extend(frames),
                        Err(err) => {
                            log::warn!("split daemon log batch: {err}");
                            break 'outer;
                        }
                    }
                }
            }
        }
    }
}

async fn send_response(conn: &ConnectionHandle, response: Response) -> bool {
    conn.send_response(response).await.is_ok()
}

fn error_response(id: u64, method: Option<String>, error: ErrorBody) -> Response {
    Response::error(id, method, error)
}

async fn read_raw_interruptible(
    reader: &mut FrameReader<OwnedReadHalf>,
    shutdown: &mut watch::Receiver<Option<ShutdownReason>>,
    close: &mut watch::Receiver<bool>,
) -> Result<Option<RawFrame>, v2ray_rs_protocol::ProtocolError> {
    if shutdown.borrow_and_update().is_some() || *close.borrow_and_update() {
        return Ok(None);
    }
    loop {
        tokio::select! {
            biased;
            _ = shutdown.changed() => {
                if shutdown.borrow_and_update().is_some() {
                    return Ok(None);
                }
            }
            _ = close.changed() => {
                if *close.borrow_and_update() {
                    return Ok(None);
                }
            }
            raw = reader.read_raw() => return raw,
        }
    }
}

async fn reader_loop(
    read_half: OwnedReadHalf,
    controller: Controller,
    conn: ConnectionHandle,
    mut close: watch::Receiver<bool>,
) {
    let mut reader = FrameReader::new(read_half);
    let mut shutdown = controller.shutdown.subscribe();

    // Handshake: the first frame must be hello.
    let first = match tokio::time::timeout(
        HELLO_TIMEOUT,
        read_raw_interruptible(&mut reader, &mut shutdown, &mut close),
    )
    .await
    {
        Ok(Ok(Some(raw))) => raw,
        Ok(Ok(None)) => return,
        Ok(Err(err)) => {
            log_read_error(&conn, err).await;
            return;
        }
        Err(_) => {
            log::debug!("closing connection before hello: timed out");
            return;
        }
    };
    if shutdown.borrow().is_some() || *close.borrow() {
        return;
    }
    let authenticated = match first {
        RawFrame::Request(raw) => {
            if raw.method != "hello" {
                let response = error_response(
                    raw.id,
                    Some(raw.method.clone()),
                    ErrorBody::unauthorized("first frame must be hello"),
                );
                let _ = send_response(&conn, response).await;
                return;
            }
            let id = raw.id;
            match raw.decode() {
                Ok(request) => match request.method {
                    Method::Hello(hello) => match hello.validate_version() {
                        Ok(()) => {
                            let success = Success::Hello(controller.hello_response(&hello));
                            let response = match Response::success(request.id, success) {
                                Ok(response) => response,
                                Err(err) => error_response(
                                    request.id,
                                    Some("hello".into()),
                                    ErrorBody::internal(err.to_string()),
                                ),
                            };
                            if !send_response(&conn, response).await {
                                return;
                            }
                            true
                        }
                        Err(error) => {
                            let response = error_response(request.id, Some("hello".into()), error);
                            let _ = send_response(&conn, response).await;
                            return;
                        }
                    },
                    _ => return,
                },
                Err(err) => {
                    let response = error_response(
                        id,
                        Some("hello".into()),
                        ErrorBody::validation_failed(err.to_string()),
                    );
                    let _ = send_response(&conn, response).await;
                    return;
                }
            }
        }
        _ => {
            let response = error_response(
                0,
                None,
                ErrorBody::unauthorized("first frame must be a hello request"),
            );
            let _ = send_response(&conn, response).await;
            return;
        }
    };
    if !authenticated {
        return;
    }

    loop {
        let raw = match read_raw_interruptible(&mut reader, &mut shutdown, &mut close).await {
            Ok(Some(raw)) => raw,
            Ok(None) => return,
            Err(err) => {
                log_read_error(&conn, err).await;
                return;
            }
        };
        if shutdown.borrow().is_some() || *close.borrow() {
            return;
        }
        match raw {
            RawFrame::Request(raw) => {
                let id = raw.id;
                let method = raw.method.clone();
                let response = match rpc::dispatch(&controller, &conn, raw).await {
                    Ok(success) => match Response::success(id, success) {
                        Ok(response) => response,
                        Err(err) => {
                            error_response(id, Some(method), ErrorBody::internal(err.to_string()))
                        }
                    },
                    Err(error) => error_response(id, Some(method), error),
                };
                if !send_response(&conn, response).await {
                    return;
                }
            }
            _ => {
                let response = error_response(
                    0,
                    None,
                    ErrorBody::validation_failed("client must send request frames"),
                );
                let _ = send_response(&conn, response).await;
                return;
            }
        }
    }
}

async fn log_read_error(conn: &ConnectionHandle, err: v2ray_rs_protocol::ProtocolError) {
    match err {
        v2ray_rs_protocol::ProtocolError::PayloadTooLarge { limit } => {
            let _ = conn
                .send_response(error_response(0, None, ErrorBody::payload_too_large(limit)))
                .await;
        }
        other => {
            log::debug!("closing connection after read error: {other}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::controller::LOG_QUEUE_CAPACITY;
    use crate::peer_auth::UserAuthorizer;
    use v2ray_rs_core::persistence::AppPaths;
    use v2ray_rs_core::profile::AppProfile;
    use v2ray_rs_core::workspace::WorkspaceStore;
    use v2ray_rs_protocol::{RecoveryState, SnapshotBody};

    #[tokio::test]
    async fn log_overflow_reports_exact_drops_after_queued_control_events() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let store = Arc::new(WorkspaceStore::new(paths.clone()));
        let controller = Controller::new(paths, store, RecoveryState::Clean);
        let log_subscription = controller.subscribe_logs();
        let control_rx = controller.subscribers.subscribe();

        let mut expected_dropped = 0u64;
        let mut first_retained = Vec::new();
        let total = LOG_QUEUE_CAPACITY + 3;
        for index in 0..total {
            let line_count = (index % 4) + 1;
            let lines: Vec<String> = (0..line_count)
                .map(|line| format!("old-{index}-{line}"))
                .collect();
            if index < 3 {
                expected_dropped += lines.len() as u64;
            } else if index == 3 {
                first_retained = lines.clone();
            }
            controller.publish_logs(LogBatch::new(1, lines, 0));
        }
        assert_eq!(expected_dropped, 6);

        controller.publish_event(Event::Advisory {
            message: "first-control".into(),
            subscription_id: None,
        });
        controller.publish_event(Event::Advisory {
            message: "second-control".into(),
            subscription_id: None,
        });

        let (peer, server) = UnixStream::pair().expect("unix socket pair");
        let (_, write_half) = server.into_split();
        let mut reader = FrameReader::new(peer);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let writer = tokio::spawn(writer_loop(write_half, cmd_rx));
        cmd_tx
            .send(StreamCmd::Configure {
                events: true,
                logs: true,
                control_rx: Some(control_rx),
                log_subscription: Some(log_subscription),
                initial_events: None,
            })
            .await
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async move {
            for expected in ["first-control", "second-control"] {
                let frame = reader.read_raw().await.unwrap().unwrap();
                match frame {
                    RawFrame::Event(Event::Advisory { message, .. }) => {
                        assert_eq!(message, expected);
                    }
                    other => panic!("expected {expected} control event, got {other:?}"),
                }
            }

            let frame = reader.read_raw().await.unwrap().unwrap();
            match frame {
                RawFrame::Log(batch) => {
                    assert_eq!(batch.dropped, expected_dropped);
                    assert_eq!(batch.lines, first_retained);
                }
                other => panic!("expected first retained log batch, got {other:?}"),
            }

            cmd_tx.send(StreamCmd::Close).await.unwrap();
            writer.await.unwrap();
        })
        .await
        .expect("writer streams control events before logs within deadline");
    }

    #[tokio::test]
    async fn newer_direct_snapshot_suppresses_queued_older_commit() {
        let (peer, server) = UnixStream::pair().expect("unix socket pair");
        let (_, write_half) = server.into_split();
        let mut reader = FrameReader::new(peer);

        let (control_tx, control_rx) = broadcast::channel(8);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        control_tx
            .send(ControlMessage::Snapshot(vec![Event::SnapshotCommit {
                revision: 5,
            }]))
            .unwrap();
        control_tx
            .send(ControlMessage::Event(Event::Advisory {
                message: "after-old".into(),
                subscription_id: None,
            }))
            .unwrap();

        let writer = tokio::spawn(writer_loop(write_half, cmd_rx));
        cmd_tx
            .send(StreamCmd::Configure {
                events: true,
                logs: false,
                control_rx: Some(control_rx),
                log_subscription: None,
                initial_events: None,
            })
            .await
            .unwrap();
        cmd_tx
            .send(StreamCmd::Snapshot(vec![
                Event::SnapshotPart {
                    revision: 6,
                    part_index: 0,
                    part_count: 1,
                    body: SnapshotBody::Core {
                        offset: 0,
                        total_len: 2,
                        chunk: "{}".into(),
                    },
                },
                Event::SnapshotCommit { revision: 6 },
            ]))
            .await
            .unwrap();

        let first = tokio::time::timeout(Duration::from_secs(5), reader.read_raw())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match first {
            RawFrame::Event(Event::SnapshotPart {
                revision,
                part_index,
                part_count,
                ..
            }) => {
                assert_eq!((revision, part_index, part_count), (6, 0, 1));
            }
            other => panic!("expected newer snapshot part, got {other:?}"),
        }

        let second = tokio::time::timeout(Duration::from_secs(5), reader.read_raw())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match second {
            RawFrame::Event(Event::SnapshotCommit { revision }) => assert_eq!(revision, 6),
            other => panic!("expected newer snapshot commit, got {other:?}"),
        }

        let third = tokio::time::timeout(Duration::from_secs(5), reader.read_raw())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match third {
            RawFrame::Event(Event::Advisory { message, .. }) => {
                assert_eq!(message, "after-old");
            }
            other => panic!("expected advisory after filtered snapshot, got {other:?}"),
        }

        cmd_tx.send(StreamCmd::Close).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), writer)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn bound_listener_removes_socket_on_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("v2ray-rsd.sock");
        let auth = UserAuthorizer::current();
        let listener = bind(&socket, &auth, false).await.unwrap();
        let mode = std::fs::symlink_metadata(&socket)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        drop(listener);
        assert!(std::fs::symlink_metadata(&socket).is_err());
    }

    #[tokio::test]
    async fn bound_listener_keeps_replaced_socket_path() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("v2ray-rsd.sock");
        let auth = UserAuthorizer::current();
        let listener = bind(&socket, &auth, false).await.unwrap();
        std::fs::remove_file(&socket).unwrap();
        let replacement = UnixListener::bind(&socket).unwrap();
        drop(listener);
        assert!(std::fs::symlink_metadata(&socket).is_ok());
        drop(replacement);
    }

    #[tokio::test]
    async fn bind_replaces_stale_socket() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("v2ray-rsd.sock");
        {
            let _stale = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        }
        let auth = UserAuthorizer::current();
        let listener = bind(&socket, &auth, false).await.unwrap();
        drop(listener);
        assert!(std::fs::symlink_metadata(&socket).is_err());
    }

    #[tokio::test]
    async fn bind_refuses_symlink_without_removing_it() {
        let tmp = tempfile::tempdir().unwrap();
        let victim = tmp.path().join("victim");
        let socket = tmp.path().join("v2ray-rsd.sock");
        std::fs::write(&victim, "keep").unwrap();
        std::os::unix::fs::symlink(&victim, &socket).unwrap();
        let auth = UserAuthorizer::current();
        assert!(bind(&socket, &auth, false).await.is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
        assert!(
            std::fs::symlink_metadata(&socket)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[tokio::test]
    async fn oversized_reply_returns_payload_too_large_and_keeps_stream_alive() {
        let (peer, server) = UnixStream::pair().expect("unix socket pair");
        let (_, write_half) = server.into_split();
        let mut reader = FrameReader::new(peer);
        let (cmd_tx, cmd_rx) = mpsc::channel(4);
        let writer = tokio::spawn(writer_loop(write_half, cmd_rx));

        let oversized = Response::success(
            7,
            Success::ConfigPreview(v2ray_rs_protocol::ConfigPreviewResult {
                config: "x".repeat(v2ray_rs_protocol::MAX_FRAME_BYTES + 1024),
            }),
        )
        .expect("serialize oversized response");
        let followup = Response::success(
            8,
            Success::ConfigPreview(v2ray_rs_protocol::ConfigPreviewResult {
                config: "{}".into(),
            }),
        )
        .expect("serialize follow-up response");
        cmd_tx.send(StreamCmd::Reply(oversized)).await.unwrap();
        cmd_tx.send(StreamCmd::Reply(followup)).await.unwrap();

        let first = tokio::time::timeout(Duration::from_secs(5), reader.read_raw())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match first {
            RawFrame::Response(response) => {
                assert_eq!(response.id, 7);
                assert_eq!(response.method.as_deref(), Some("config_preview"));
                let error = response.error.expect("oversized reply must return error");
                assert_eq!(error.code, v2ray_rs_protocol::ErrorCode::PayloadTooLarge);
            }
            other => panic!("expected PayloadTooLarge response, got {other:?}"),
        }

        let second = tokio::time::timeout(Duration::from_secs(5), reader.read_raw())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match second {
            RawFrame::Response(response) => {
                assert_eq!(response.id, 8);
                assert!(response.error.is_none(), "follow-up reply must succeed");
                let preview: v2ray_rs_protocol::ConfigPreviewResult =
                    response.decode("config_preview").expect("decode follow-up");
                assert_eq!(preview.config, "{}");
            }
            other => panic!("expected follow-up response, got {other:?}"),
        }

        cmd_tx.send(StreamCmd::Close).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), writer)
            .await
            .unwrap()
            .unwrap();
    }
}
