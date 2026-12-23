use std::time::Instant;

use agent_types::NormPoint;
use agent_types::config::{Config, DeciderConfig};
use serde_json::{Map, Value, json};

use super::data::Target;
use super::image::ImageSource;
use super::model::{BatchOutput, cached_tokens, number, question_name, redact, token_count};

#[derive(Debug)]
pub(crate) struct ValenGrounder {
    config: DeciderConfig,
    client: reqwest::Client,
}

impl ValenGrounder {
    pub fn new(config: &Config, model: &str) -> anyhow::Result<Self> {
        let mut decider = config.decider.clone();
        decider.model = model.to_owned();
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(decider.timeout_secs))
            .build()
            .map_err(|error| anyhow::anyhow!("could not build Valen client: {error}"))?;
        Ok(Self {
            config: decider,
            client,
        })
    }

    pub async fn locate(
        &self,
        source: &ImageSource,
        targets: &[Target],
    ) -> Result<BatchOutput, String> {
        let jpeg = source.jpeg_data_url()?;
        let mut questions = Map::new();
        for (index, target) in targets.iter().enumerate() {
            questions.insert(
                question_name(index),
                json!({"type": "bbox", "instructions": target.label, "image": 0}),
            );
        }
        // The deployed Valen plugin forbids the hosted API's assets form; it
        // takes a top-level images list of base64 data URLs (plugin commit
        // 35f673ac, serving/vllm protocol.py). jpeg_data_url already includes
        // the data: prefix.
        let body = json!({
            "model": self.config.model,
            "state": "Locate each requested element",
            "images": [{"url": jpeg}],
            "questions": questions,
        });
        let endpoint = format!("{}/systemone", self.config.base_url.trim_end_matches('/'));
        let started = Instant::now();
        let mut request = self.client.post(endpoint).json(&body);
        if !self.config.api_key.is_empty() {
            request = request.bearer_auth(self.config.api_key.expose());
        }
        let response = request
            .send()
            .await
            .map_err(|error| self.error_text(error.without_url().to_string()))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|error| self.error_text(error.without_url().to_string()))?;
        if !status.is_success() {
            let body = String::from_utf8_lossy(&bytes);
            return Err(self.error_text(body.chars().take(300).collect()));
        }
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("invalid Valen JSON response: {error}"))?;
        let answers = value
            .get("answers")
            .and_then(Value::as_object)
            .ok_or_else(|| "Valen response has no answers object".to_string())?;
        let mut points = Vec::with_capacity(targets.len());
        let mut confidence = Vec::with_capacity(targets.len());
        for index in 0..targets.len() {
            let name = question_name(index);
            let answer = answers
                .get(&name)
                .ok_or_else(|| format!("question {name}: missing answer"))?;
            if answer.get("type").and_then(Value::as_str) != Some("bbox") {
                return Err(format!("question {name}: expected bbox answer"));
            }
            let coordinates = answer
                .get("point")
                .and_then(Value::as_array)
                .filter(|values| values.len() == 2)
                .ok_or_else(|| format!("question {name}: invalid point"))?;
            let x =
                number(coordinates.first()).ok_or_else(|| format!("question {name}: invalid x"))?;
            let y =
                number(coordinates.get(1)).ok_or_else(|| format!("question {name}: invalid y"))?;
            if !(0.0..=1.5).contains(&x) || !(0.0..=1.5).contains(&y) {
                return Err(format!("question {name}: point is out of range"));
            }
            let confidence_value = number(answer.get("confidence"))
                .filter(|value| (0.0..=1.0).contains(value))
                .ok_or_else(|| format!("question {name}: invalid confidence"))?;
            points.push(NormPoint::new(x, y));
            confidence.push(confidence_value);
        }
        let usage = value.get("usage");
        Ok(BatchOutput {
            points,
            confidence,
            latency: started.elapsed(),
            usage: agent_types::Usage {
                prompt_tokens: token_count(usage, "input_tokens", "prompt_tokens"),
                completion_tokens: token_count(usage, "output_tokens", "completion_tokens"),
                cached_tokens: cached_tokens(usage),
            },
        })
    }

    fn error_text(&self, text: String) -> String {
        redact(text, self.config.api_key.expose(), &self.config.base_url)
    }
}
