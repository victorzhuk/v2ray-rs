use std::collections::VecDeque;
use std::path::Path;

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::error::{ErrorBody, ProtocolError};
use crate::frame::{Frame, FrameReader, LogBatch, Method, RawFrame, Request, Response};
use crate::types::{Event, HelloRequest, HelloResponse};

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
    events: VecDeque<Event>,
    logs: VecDeque<LogBatch>,
    pending_log_dropped: u64,
    desync: Option<TerminalError>,
    next_id: u64,
}

impl<S> ClientConnection<S> {
    pub fn new(stream: S) -> Self {
        Self {
            reader: FrameReader::new(stream),
            events: VecDeque::new(),
            logs: VecDeque::new(),
            pending_log_dropped: 0,
            desync: None,
            next_id: 1,
        }
    }

    pub fn from_parts(reader: FrameReader<S>) -> Self {
        Self {
            reader,
            events: VecDeque::new(),
            logs: VecDeque::new(),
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
}

impl<S: AsyncRead + AsyncWrite + Unpin> ClientConnection<S> {
    async fn send_frame(&mut self, frame: &Frame) -> Result<(), ProtocolError> {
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

    fn queue_event(&mut self, event: Event) -> Result<(), ProtocolError> {
        if self.events.len() >= MAX_BUFFERED_EVENTS {
            return Err(self.desync(format!(
                "event buffer overflowed {MAX_BUFFERED_EVENTS} pending events while draining another lane"
            )));
        }
        self.events.push_back(event);
        Ok(())
    }

    fn queue_log(&mut self, batch: LogBatch) {
        while self.logs.len() >= MAX_BUFFERED_LOGS {
            if let Some(evicted) = self.logs.pop_front() {
                self.pending_log_dropped = self
                    .pending_log_dropped
                    .saturating_add(evicted.lines.len() as u64);
                self.pending_log_dropped = self.pending_log_dropped.saturating_add(evicted.dropped);
            }
        }
        self.logs.push_back(batch);
    }

    fn take_log_batch(&mut self, mut batch: LogBatch) -> LogBatch {
        if self.pending_log_dropped > 0 {
            batch.dropped = batch.dropped.saturating_add(self.pending_log_dropped);
            self.pending_log_dropped = 0;
        }
        batch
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
        if let Some(returned) = response.method.as_deref() {
            if returned != method_name {
                return Err(ProtocolError::MethodMismatch {
                    expected: method_name.to_string(),
                    got: Some(returned.to_string()),
                });
            }
        }
        Ok(response)
    }

    pub async fn read_event(&mut self) -> Result<Event, ProtocolError> {
        self.check_desync()?;
        if let Some(event) = self.events.pop_front() {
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
        if let Some(batch) = self.logs.pop_front() {
            return Ok(self.take_log_batch(batch));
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
        self.read_raw_terminal().await
    }
}
