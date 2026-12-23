//! The client side of `agent serve`.
//!
//! The service owns the engine and listens on one Unix socket; a tool call
//! here opens its own connection, sends one `ClientMessage` per line and
//! reads one `ServerMessage` per line. Nothing is kept between calls: the
//! service is the only owner of the run, so a restarted `agent-mcp` must not
//! lose it.

use std::{io, path::PathBuf, time::Duration};

use agent_types::session::{
    ClientMessage, ServerMessage, SessionCommand, SessionEvent, SessionStatus,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    time::timeout,
};

/// The sentence every tool answer carries while `agent serve` is not running.
pub const NOT_RUNNING: &str = "The agent isn't running. Start it with `agent serve`.";

/// How long a tool waits for the service to greet it with a status.
const GREET_TIMEOUT: Duration = Duration::from_secs(10);

/// How long `cancel_task` waits for the service to report the new state.
pub const CANCEL_TIMEOUT: Duration = Duration::from_secs(3);

/// Why a tool call could not reach the service.
#[derive(Debug)]
pub enum ServiceError {
    /// No service answered at the socket path; the "start it first" case.
    NotRunning,
    /// The socket broke in the middle of a call.
    Broken(io::Error),
    /// The connection ended before the call finished.
    Closed,
    /// A message could not be encoded, or arrived unreadable.
    BadMessage(String),
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRunning => formatter.write_str(NOT_RUNNING),
            Self::Broken(error) => {
                write!(
                    formatter,
                    "the connection to the agent service broke: {error}"
                )
            }
            Self::Closed => formatter.write_str("the agent service closed the connection"),
            Self::BadMessage(what) => formatter.write_str(what),
        }
    }
}

impl std::error::Error for ServiceError {}

impl From<io::Error> for ServiceError {
    fn from(error: io::Error) -> Self {
        Self::Broken(error)
    }
}

/// Where `agent serve` listens, the same rule the desktop UI uses: the
/// environment variable wins, then the runtime directory, then a temporary
/// directory.
#[must_use]
pub fn socket_path() -> PathBuf {
    if let Ok(path) = std::env::var("HELLO_COMPUTER_SOCKET") {
        return PathBuf::from(path);
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("hello-computer.sock")
}

/// One connection to `agent serve`. The stream is split in two: the reader
/// keeps one end and writes use the other, so a blocked write cannot hide an
/// incoming status.
pub struct ServiceClient {
    reader: BufReader<tokio::io::ReadHalf<UnixStream>>,
    writer: tokio::io::WriteHalf<UnixStream>,
}

impl ServiceClient {
    /// Connects and returns the client plus the status the service greets
    /// with. A missing socket file and a refused connection both mean the
    /// service is not running.
    pub async fn connect() -> Result<(Self, SessionStatus), ServiceError> {
        let path = socket_path();
        let stream = UnixStream::connect(&path).await.map_err(|error| {
            let stale = matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            );
            if stale {
                ServiceError::NotRunning
            } else {
                ServiceError::Broken(error)
            }
        })?;
        let (reader, writer) = tokio::io::split(stream);
        let mut client = Self {
            reader: BufReader::new(reader),
            writer,
        };
        let status = timeout(GREET_TIMEOUT, client.read_status())
            .await
            .map_err(|_| ServiceError::Closed)?;
        let Some(status) = status? else {
            // The service closed the connection before greeting us.
            return Err(ServiceError::Closed);
        };
        Ok((client, status))
    }

    /// Reads lines until a status event arrives and returns it. Microphone
    /// states and trace events are skipped; an unreadable line is logged and
    /// skipped too, because one odd line should not end a call. `None` when
    /// the connection ends first.
    pub async fn read_status(&mut self) -> Result<Option<SessionStatus>, ServiceError> {
        let mut line = String::new();
        loop {
            line.clear();
            if self.reader.read_line(&mut line).await? == 0 {
                return Ok(None);
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<ServerMessage>(trimmed) {
                Ok(ServerMessage::Event(SessionEvent::Status { status })) => {
                    return Ok(Some(status));
                }
                Ok(_) => continue,
                Err(error) => {
                    tracing::warn!(%error, line = %trimmed, "skipping an unreadable service line");
                }
            }
        }
    }

    /// Sends one command, such as the start of a run or a cancel.
    pub async fn send(&mut self, command: &SessionCommand) -> Result<(), ServiceError> {
        let line = serde_json::to_string(&ClientMessage::Command(command.clone()))
            .map_err(|error| ServiceError::BadMessage(error.to_string()))?;
        self.writer.write_all(line.as_bytes()).await?;
        self.writer.write_all(b"\n").await?;
        self.writer.flush().await?;
        Ok(())
    }
}
