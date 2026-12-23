//! Live-model connectivity checks used by the agent's `--probe` command.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use agent_types::{
    ChatModel, ChatPart, ChatRequest, ChatRole, ChatTurn, Decider, DecisionRequest, Effort,
    ModelError, Question, QuestionKind,
    config::{Config, DeciderKind},
};
use image::{Rgb, RgbImage};
use serde_json::{Value, json};

use crate::{planner::ChatClient, valen::ValenDecider};

/// The result of one independent model check.
#[derive(Debug)]
pub struct ProbeResult {
    pub name: String,
    pub ok: bool,
    pub detail: String,
    pub latency: Duration,
}

/// Check the configured models without stopping after a failed check.
pub async fn probe(config: &Config) -> Vec<ProbeResult> {
    let client = ChatClient::new(&config.planner);
    let image = Arc::new(test_image());
    let request = probe_request(Arc::clone(&image));
    let mut results = Vec::new();

    let started = Instant::now();
    match &client {
        Ok(client) => match client.list_models().await {
            Ok(models) => {
                let ok = models.iter().any(|model| model == &config.planner.model);
                let detail = if ok {
                    "configured model listed".to_string()
                } else {
                    format!(
                        "configured model not listed; {} models returned",
                        models.len()
                    )
                };
                results.push(ProbeResult {
                    name: "planner: model list".into(),
                    ok,
                    detail,
                    latency: started.elapsed(),
                });
            }
            Err(error) => results.push(error_result(
                "planner: model list",
                &error,
                started.elapsed(),
            )),
        },
        Err(error) => results.push(error_result("planner: model list", error, Duration::ZERO)),
    }

    let started = Instant::now();
    match &client {
        Ok(client) => match client.complete(request.clone()).await {
            Ok(response) => {
                let ok = centre_ok(response.json.as_ref());
                results.push(ProbeResult {
                    name: "planner: screenshot + JSON".into(),
                    ok,
                    detail: format!(
                        "answer={}; prompt_tokens={}, completion_tokens={}, cached_tokens={}",
                        response.text,
                        response.usage.prompt_tokens,
                        response.usage.completion_tokens,
                        response.usage.cached_tokens
                    ),
                    latency: response.latency,
                });
            }
            Err(error) => results.push(error_result(
                "planner: screenshot + JSON",
                &error,
                started.elapsed(),
            )),
        },
        Err(error) => results.push(error_result(
            "planner: screenshot + JSON",
            error,
            Duration::ZERO,
        )),
    }

    // This is deliberately a fresh call with the same request, including the image.
    let started = Instant::now();
    match &client {
        Ok(client) => match client.complete(request).await {
            Ok(response) => results.push(ProbeResult {
                name: "planner: prefix cache".into(),
                ok: true,
                detail: format!(
                    "cached_tokens={} / prompt_tokens={}",
                    response.usage.cached_tokens, response.usage.prompt_tokens
                ),
                latency: response.latency,
            }),
            Err(error) => results.push(error_result(
                "planner: prefix cache",
                &error,
                started.elapsed(),
            )),
        },
        Err(error) => results.push(error_result("planner: prefix cache", error, Duration::ZERO)),
    }

    if config.decider.kind == DeciderKind::Valen {
        let started = Instant::now();
        match ValenDecider::new(&config.decider) {
            Ok(decider) => match decider.decide(valen_request(Arc::clone(&image))).await {
                Ok(response) => {
                    let ok = ["rectangle_present", "rectangle_color", "rectangle_box"]
                        .iter()
                        .all(|name| response.answers.contains_key(*name));
                    results.push(ProbeResult {
                            name: "valen: yes/no + choice + box".into(),
                            ok,
                            detail: format!(
                                "answers={:?}; prompt_tokens={}, completion_tokens={}, cached_tokens={}",
                                response.answers,
                                response.usage.prompt_tokens,
                                response.usage.completion_tokens,
                                response.usage.cached_tokens
                            ),
                            latency: response.latency,
                        });
                }
                Err(error) => results.push(error_result(
                    "valen: yes/no + choice + box",
                    &error,
                    started.elapsed(),
                )),
            },
            Err(error) => results.push(error_result(
                "valen: yes/no + choice + box",
                &error,
                Duration::ZERO,
            )),
        }
    }

    results
}

fn error_result(name: &str, error: &ModelError, latency: Duration) -> ProbeResult {
    ProbeResult {
        name: name.into(),
        ok: false,
        detail: error.to_string(),
        latency,
    }
}

fn centre_ok(json: Option<&Value>) -> bool {
    let Some(json) = json else {
        return false;
    };
    let (Some(x), Some(y)) = (
        json.get("x").and_then(Value::as_i64),
        json.get("y").and_then(Value::as_i64),
    ) else {
        return false;
    };
    x.abs_diff(750) <= 40 && y.abs_diff(250) <= 40
}

fn probe_request(image: Arc<RgbImage>) -> ChatRequest {
    let schema = json!({
        "type": "object",
        "properties": {
            "x": {"type": "integer", "minimum": 0, "maximum": 1000},
            "y": {"type": "integer", "minimum": 0, "maximum": 1000},
        },
        "required": ["x", "y"],
        "additionalProperties": false,
    });
    ChatRequest {
        turns: vec![ChatTurn {
            role: ChatRole::User,
            parts: vec![
                ChatPart::Text(
                    "Find the centre of the solid blue rectangle. Return only JSON with integer x and y coordinates on a 0-1000 scale, with (0, 0) at the top-left."
                        .into(),
                ),
                ChatPart::Image(image),
            ],
        }],
        schema: Some(("rectangle_centre".into(), schema)),
        effort: Effort::Low,
        max_tokens: 2000,
    }
}

fn valen_request(image: Arc<RgbImage>) -> DecisionRequest {
    DecisionRequest {
        image,
        state: "Probe the 1280x800 image and identify its solid blue rectangle.".into(),
        questions: vec![
            Question {
                name: "rectangle_present".into(),
                instructions: "Is the solid blue rectangle present?".into(),
                kind: QuestionKind::YesNo {
                    when_true: Some("The rectangle is visible.".into()),
                    when_false: Some("The rectangle is not visible.".into()),
                },
            },
            Question {
                name: "rectangle_color".into(),
                instructions: "What color is the solid rectangle?".into(),
                kind: QuestionKind::Choice {
                    options: vec![
                        ("blue".into(), "The rectangle is blue.".into()),
                        ("red".into(), "The rectangle is red.".into()),
                    ],
                },
            },
            Question {
                name: "rectangle_box".into(),
                instructions: "Locate the solid blue rectangle and return its box and centre."
                    .into(),
                kind: QuestionKind::Locate,
            },
        ],
    }
}

fn test_image() -> RgbImage {
    let mut image = RgbImage::from_pixel(1280, 800, Rgb([230, 230, 230]));
    // The rectangle is centred at pixel (960, 200), or (750, 250) on the model scale.
    for y in 170..230 {
        for x in 880..1040 {
            image.put_pixel(x, y, Rgb([0, 0, 255]));
        }
    }
    image
}
