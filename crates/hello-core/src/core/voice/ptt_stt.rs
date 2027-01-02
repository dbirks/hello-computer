//! Push-to-talk transcription over an OpenAI-compatible HTTP endpoint.

use std::sync::Once;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::multipart::{Form, Part};
use serde_json::Value;
use thiserror::Error;

use super::VoiceController;
use crate::core::bus::{AppCommand, AppEvent, EventBus};

#[derive(Debug, Error)]
pub enum SttError {
    #[error("failed to construct STT HTTP client: {0}")]
    HttpClient(#[source] reqwest::Error),
    #[error("STT request failed: {0}")]
    Transport(#[source] reqwest::Error),
    #[error("STT endpoint returned HTTP {status}: {body}")]
    HttpStatus { status: u16, body: String },
    #[error("invalid STT JSON response: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid STT multipart payload: {0}")]
    Multipart(String),
    #[error("invalid STT response: {0}")]
    Protocol(String),
    #[error("STT EventBus command queue is full or closed")]
    Bus,
}

pub struct PttSttClient {
    endpoint: String,
    model: String,
    bearer_token: Option<String>,
    http: reqwest::Client,
    pub bus: EventBus,
}

impl PttSttClient {
    /// `endpoint` may be either a server base URL or the full transcription
    /// URL.  The bearer token is optional and is never included in errors.
    pub fn new(
        endpoint: impl Into<String>,
        model: impl Into<String>,
        bearer_token: Option<String>,
        bus: EventBus,
    ) -> Result<Self, SttError> {
        install_rustls_provider();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(SttError::HttpClient)?;
        let endpoint = endpoint.into();
        let endpoint = endpoint.trim_end_matches('/').to_string();
        let endpoint = if endpoint.ends_with("/v1/audio/transcriptions") {
            endpoint
        } else {
            format!("{endpoint}/v1/audio/transcriptions")
        };
        Ok(Self {
            endpoint,
            model: model.into(),
            bearer_token: bearer_token.filter(|token| !token.trim().is_empty()),
            http,
            bus,
        })
    }

    pub async fn transcribe_wav(&self, wav_bytes: Vec<u8>) -> Result<String, SttError> {
        let file = Part::bytes(wav_bytes)
            .file_name("utterance.wav")
            .mime_str("audio/wav")
            .map_err(|error| SttError::Multipart(error.to_string()))?;
        let form = Form::new()
            .part("file", file)
            .text("model", self.model.clone());
        let mut request = self.http.post(&self.endpoint).multipart(form);
        if let Some(token) = self.bearer_token.as_deref() {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.map_err(SttError::Transport)?;
        let status = response.status();
        let body = response.text().await.map_err(SttError::Transport)?;
        if !status.is_success() {
            return Err(SttError::HttpStatus {
                status: status.as_u16(),
                body,
            });
        }
        let value: Value = serde_json::from_str(&body)?;
        let text = value.get("text").and_then(Value::as_str).ok_or_else(|| {
            SttError::Protocol("response is missing a string text field".to_string())
        })?;
        Ok(text.to_string())
    }

    pub async fn submit_utterance(
        &self,
        wav_bytes: Vec<u8>,
        update_active: bool,
    ) -> Result<String, SttError> {
        let transcript = self.transcribe_wav(wav_bytes).await?;
        let command = if update_active {
            AppCommand::UpdateGoal {
                goal: transcript.clone(),
            }
        } else {
            AppCommand::StartTask {
                goal: transcript.clone(),
                mode: None,
            }
        };
        self.bus
            .cmds_tx
            .try_send(command)
            .map_err(|_| SttError::Bus)?;
        self.bus.emit(AppEvent::VoiceEvent {
            kind: "transcript".to_string(),
            text: Some(transcript.clone()),
        });
        Ok(transcript)
    }
}

#[async_trait]
impl VoiceController for PttSttClient {
    async fn start(&mut self) -> anyhow::Result<()> {
        // PTT has no persistent connection to start.
        Ok(())
    }

    async fn stop(&mut self) -> anyhow::Result<()> {
        Ok(())
    }

    async fn notify_cua_event(&mut self, _event: &AppEvent) -> anyhow::Result<()> {
        // Background CUA narration belongs to the full-duplex controller.
        Ok(())
    }
}

static STT_RUSTLS_PROVIDER_ONCE: Once = Once::new();

fn install_rustls_provider() {
    STT_RUSTLS_PROVIDER_ONCE.call_once(|| {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::task::JoinHandle;

    #[tokio::test]
    async fn submits_multipart_and_emits_commands_and_transcripts() {
        let (url, server) = spawn_stt_server().await;
        let (bus, mut commands) = EventBus::new();
        let mut events = bus.subscribe();
        let client =
            PttSttClient::new(url, "test-model", Some("test-token".to_string()), bus).unwrap();

        let first = client
            .submit_utterance(b"RIFF-first".to_vec(), false)
            .await
            .unwrap();
        assert_eq!(first, "open the inbox");
        match commands.recv().await.unwrap() {
            AppCommand::StartTask { goal, mode: None } => assert_eq!(goal, first),
            other => panic!("unexpected command: {other:?}"),
        }
        match events.recv().await.unwrap() {
            AppEvent::VoiceEvent { kind, text } => {
                assert_eq!(kind, "transcript");
                assert_eq!(text.as_deref(), Some(first.as_str()));
            }
            other => panic!("unexpected event: {other:?}"),
        }

        let second = client
            .submit_utterance(b"RIFF-second".to_vec(), true)
            .await
            .unwrap();
        assert_eq!(second, "update the goal");
        match commands.recv().await.unwrap() {
            AppCommand::UpdateGoal { goal } => assert_eq!(goal, second),
            other => panic!("unexpected command: {other:?}"),
        }
        match events.recv().await.unwrap() {
            AppEvent::VoiceEvent { kind, text } => {
                assert_eq!(kind, "transcript");
                assert_eq!(text.as_deref(), Some(second.as_str()));
            }
            other => panic!("unexpected event: {other:?}"),
        }
        server.await.unwrap();
    }

    async fn spawn_stt_server() -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            for index in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = read_http_request(&mut stream).await;
                let headers = String::from_utf8_lossy(&request);
                assert!(headers.starts_with("POST /v1/audio/transcriptions "));
                assert!(headers
                    .to_ascii_lowercase()
                    .contains("authorization: bearer test-token"));
                assert!(headers.contains("name=\"file\""));
                assert!(headers.contains("name=\"model\""));
                assert!(headers.contains("test-model"));
                let text = if index == 0 {
                    "open the inbox"
                } else {
                    "update the goal"
                };
                let body = format!("{{\"text\":\"{text}\"}}");
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        (format!("http://{address}"), handle)
    }

    async fn read_http_request(stream: &mut TcpStream) -> Vec<u8> {
        let mut data = Vec::new();
        let mut buffer = [0_u8; 4096];
        let header_end = loop {
            let read = stream.read(&mut buffer).await.unwrap();
            assert!(read > 0, "connection closed before HTTP headers");
            data.extend_from_slice(&buffer[..read]);
            if let Some(position) = find_bytes(&data, b"\r\n\r\n") {
                break position + 4;
            }
        };
        let headers = String::from_utf8_lossy(&data[..header_end]);
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if name.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        while data.len() < header_end + content_length {
            let read = stream.read(&mut buffer).await.unwrap();
            assert!(read > 0, "connection closed before HTTP body");
            data.extend_from_slice(&buffer[..read]);
        }
        data
    }

    fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }
}
