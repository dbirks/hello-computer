use std::time::Duration;

use super::Backend;
use super::data::Target;
use super::image::ImageSource;
use super::{chat::ChatGrounder, valen::ValenGrounder};
use agent_types::config::Config;
use agent_types::{NormPoint, Usage};

#[derive(Debug)]
pub(crate) struct BatchOutput {
    pub points: Vec<NormPoint>,
    pub confidence: Vec<f64>,
    pub latency: Duration,
    pub usage: Usage,
}

#[derive(Debug)]
pub(crate) enum Grounder {
    Chat(ChatGrounder),
    Valen(ValenGrounder),
}

impl Grounder {
    pub fn new(backend: Backend, config: &Config, model: &str) -> anyhow::Result<Self> {
        match backend {
            Backend::Chat => Ok(Self::Chat(ChatGrounder::new(config, model)?)),
            Backend::Valen => Ok(Self::Valen(ValenGrounder::new(config, model)?)),
        }
    }

    pub async fn locate(
        &self,
        source: &ImageSource,
        targets: &[Target],
    ) -> Result<BatchOutput, String> {
        match self {
            Self::Chat(grounder) => grounder.locate(source, targets).await,
            Self::Valen(grounder) => grounder.locate(source, targets).await,
        }
    }
}

pub(crate) fn question_name(index: usize) -> String {
    format!("q{index}")
}

pub(crate) fn number(value: Option<&serde_json::Value>) -> Option<f64> {
    value
        .and_then(serde_json::Value::as_f64)
        .filter(|number| number.is_finite())
}

pub(crate) fn token_count(
    value: Option<&serde_json::Value>,
    primary: &str,
    alternate: &str,
) -> u32 {
    value
        .and_then(|value| value.get(primary))
        .or_else(|| value.and_then(|value| value.get(alternate)))
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(0)
}

pub(crate) fn cached_tokens(value: Option<&serde_json::Value>) -> u32 {
    value
        .and_then(|value| value.get("cached_tokens"))
        .and_then(serde_json::Value::as_u64)
        .or_else(|| {
            value
                .and_then(|value| value.get("prompt_tokens_details"))
                .and_then(|details| details.get("cached_tokens"))
                .and_then(serde_json::Value::as_u64)
        })
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(0)
}

pub(crate) fn redact(mut text: String, key: &str, base_url: &str) -> String {
    for url in [base_url, base_url.trim_end_matches('/')] {
        if !url.is_empty() {
            text = text.replace(url, "[redacted]");
        }
    }
    if !key.is_empty() {
        text = text.replace(key, "[redacted]");
    }
    text.chars().take(500).collect()
}

pub(crate) fn usage_from_json(value: &serde_json::Value) -> Usage {
    let usage = value.get("usage");
    Usage {
        prompt_tokens: token_count(usage, "input_tokens", "prompt_tokens"),
        completion_tokens: token_count(usage, "output_tokens", "completion_tokens"),
        cached_tokens: cached_tokens(usage),
    }
}
