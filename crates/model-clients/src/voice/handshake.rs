//! The handshake: wait for the native `session.ready` after `session.start`,
//! and map handshake failures without leaking the URL or the credential.

use std::time::Duration;

use agent_types::ModelError;
use futures_util::StreamExt;
use serde_json::Value;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{self, Message};

use super::client::VoiceReader;

/// The first connection to a cold server can take minutes while CUDA
/// kernels initialize (upstream README), so the wait is generous.
const READY_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) fn connect_error(error: tungstenite::Error) -> ModelError {
    match error {
        tungstenite::Error::Http(response) => ModelError::Status {
            status: response.status().as_u16(),
            body: "voice WebSocket handshake rejected".into(),
        },
        _ => ModelError::Transport("could not connect voice WebSocket".into()),
    }
}

pub(crate) async fn wait_ready(reader: &mut VoiceReader) -> Result<(), ModelError> {
    let ready = timeout(READY_TIMEOUT, async {
        loop {
            match reader.next().await {
                Some(Ok(Message::Text(text))) => {
                    let event: Value = serde_json::from_str(text.as_str()).map_err(|_| {
                        ModelError::BadResponse("invalid session.start reply".into())
                    })?;
                    if event.get("type").and_then(Value::as_str) == Some("session.ready") {
                        return Ok(());
                    }
                    return Err(ModelError::BadResponse(
                        "expected session.ready from voice server".into(),
                    ));
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => {
                    return Err(ModelError::Transport(
                        "voice server closed before session.ready".into(),
                    ));
                }
                Some(Ok(_)) => {
                    return Err(ModelError::BadResponse(
                        "unexpected binary voice event before session.ready".into(),
                    ));
                }
                Some(Err(
                    tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed,
                )) => {
                    return Err(ModelError::Transport(
                        "voice server closed before session.ready".into(),
                    ));
                }
                Some(Err(_)) => {
                    return Err(ModelError::Transport(
                        "voice WebSocket failed during session.ready".into(),
                    ));
                }
            }
        }
    })
    .await;
    match ready {
        Ok(result) => result,
        Err(_) => Err(ModelError::Transport(
            "timed out waiting for voice session.ready".into(),
        )),
    }
}
