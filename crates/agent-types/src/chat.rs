//! A general vision-language model that answers a prompt, optionally as strict JSON.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use image::RgbImage;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ModelError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    None,
    #[default]
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone)]
pub enum ChatPart {
    Text(String),
    /// The client picks the encoding.
    Image(Arc<RgbImage>),
}

#[derive(Debug, Clone)]
pub struct ChatTurn {
    pub role: ChatRole,
    pub parts: Vec<ChatPart>,
}

impl ChatTurn {
    #[must_use]
    pub fn text(role: ChatRole, text: impl Into<String>) -> Self {
        Self {
            role,
            parts: vec![ChatPart::Text(text.into())],
        }
    }
}

/// Put parts that never change first. Servers cache the longest unchanged prefix.
#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub turns: Vec<ChatTurn>,
    /// Name and JSON schema the answer must match.
    pub schema: Option<(String, Value)>,
    pub effort: Effort,
    pub max_tokens: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Usage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    /// Prompt tokens the server reused from its cache.
    pub cached_tokens: u32,
}

#[derive(Debug, Clone)]
pub struct ChatResponse {
    pub text: String,
    /// The parsed answer. Always present when the request had a schema.
    pub json: Option<Value>,
    pub usage: Usage,
    pub latency: Duration,
}

#[async_trait]
pub trait ChatModel: Send + Sync {
    fn name(&self) -> &str;
    async fn complete(&self, request: ChatRequest) -> Result<ChatResponse, ModelError>;

    /// Like `complete`, but sends the answer's text so far to `partial` as
    /// it grows. The default sends the whole text once, at the end.
    ///
    /// The channel is a `watch` so a slow or absent reader never blocks the
    /// model: each send replaces the previous text. A dropped receiver is not
    /// an error; the answer is still returned whole.
    async fn complete_streaming(
        &self,
        request: ChatRequest,
        partial: tokio::sync::watch::Sender<String>,
    ) -> Result<ChatResponse, ModelError> {
        let response = self.complete(request).await?;
        // Nothing grows incrementally here, so the whole text goes once, at
        // the end. A dropped receiver is not an error.
        let _ = partial.send(response.text.clone());
        Ok(response)
    }
}
