//! Live-model connectivity checks used by the agent's `--probe` command.

use std::{
    collections::BTreeMap,
    fmt::Display,
    sync::Arc,
    time::{Duration, Instant},
};

use agent_types::{
    Answer, ChatModel, ChatPart, ChatRequest, ChatRole, ChatTurn, Decider, DecisionRequest, Effort,
    NormPoint, Question, QuestionKind,
    config::{Config, DeciderKind},
};
use image::{Rgb, RgbImage};
use serde_json::{Value, json};

use crate::{
    chat_decider::ChatDecider, planner::ChatClient, valen::ValenDecider, voice::VoiceClient,
};

/// The result of one independent model check.
#[derive(Debug)]
pub struct ProbeResult {
    pub name: String,
    pub ok: bool,
    pub detail: String,
    pub latency: Duration,
}

// The setting each check points at when it fails, so the table always names
// what to fix. Keys and URLs never appear in a detail: the model clients
// redact them out of their errors.
const PLANNER_SETTING: &str = "the [planner] section and the PLANNER_* environment variables";
const DECIDER_SETTING: &str = "the [decider] section and the VALEN_* environment variables";
const CHAT_SETTING: &str = "the [decider] kind and the [planner] section, since the chat decider rides on the planner model";
const VOICE_SETTING: &str =
    "the [voice] section and the VOICE_WS_URL and VOICE_API_KEY environment variables";

// The two questions the decider checks ask, on one small image: a yes/no and
// a locate.
const PRESENT_QUESTION: &str = "red_square_present";
const LOCATE_QUESTION: &str = "red_square_location";
const PROBE_STATE: &str = "Find the solid red square in the 120x120 image.";

/// Check the configured models without stopping after a failed check.
///
/// Every check runs even when an earlier one failed: a dead decider must not
/// hide a healthy planner. A check that cannot run (the decider is off, voice
/// is off) is reported as skipped with `ok: true`, never as a failure.
pub async fn probe(config: &Config) -> Vec<ProbeResult> {
    let mut results = Vec::new();
    probe_planner(config, &mut results).await;
    probe_decider(config, &mut results).await;
    probe_voice(config, &mut results).await;
    results
}

/// The three planner checks: the model list, one real request and the prefix
/// cache. They share one client, so a client that cannot be built fails all
/// three; the decider and voice checks still run.
async fn probe_planner(config: &Config, results: &mut Vec<ProbeResult>) {
    const NAMES: [&str; 3] = [
        "planner: model list",
        "planner: screenshot + JSON",
        "planner: prefix cache",
    ];
    let client = match ChatClient::new(&config.planner) {
        Ok(client) => client,
        Err(error) => {
            for name in NAMES {
                results.push(fail(name, Duration::ZERO, &error, PLANNER_SETTING));
            }
            return;
        }
    };
    let request = probe_request(Arc::new(test_image()));

    let started = Instant::now();
    match client.list_models().await {
        Ok(models) if models.iter().any(|model| model == &config.planner.model) => {
            results.push(passed(
                NAMES[0],
                "configured model listed",
                started.elapsed(),
            ));
        }
        Ok(models) => {
            let detail = format!(
                "configured model not listed; {} models returned",
                models.len()
            );
            results.push(fail(NAMES[0], started.elapsed(), detail, PLANNER_SETTING));
        }
        Err(error) => results.push(fail(NAMES[0], started.elapsed(), &error, PLANNER_SETTING)),
    }

    let started = Instant::now();
    match client.complete(request.clone()).await {
        Ok(response) => {
            let detail = format!(
                "answer={}; prompt_tokens={}, completion_tokens={}, cached_tokens={}",
                response.text,
                response.usage.prompt_tokens,
                response.usage.completion_tokens,
                response.usage.cached_tokens
            );
            if centre_ok(response.json.as_ref()) {
                results.push(passed(NAMES[1], detail, response.latency));
            } else {
                let detail = format!("{detail}; the answer was not near the rectangle centre");
                results.push(fail(NAMES[1], response.latency, detail, PLANNER_SETTING));
            }
        }
        Err(error) => results.push(fail(NAMES[1], started.elapsed(), &error, PLANNER_SETTING)),
    }

    // This is deliberately a fresh call with the same request, including the image.
    let started = Instant::now();
    match client.complete(request).await {
        Ok(response) => {
            let detail = format!(
                "cached_tokens={} / prompt_tokens={}",
                response.usage.cached_tokens, response.usage.prompt_tokens
            );
            results.push(passed(NAMES[2], detail, response.latency));
        }
        Err(error) => results.push(fail(NAMES[2], started.elapsed(), &error, PLANNER_SETTING)),
    }
}

/// The decider checks, per the configured kind. `off` is skipped, not failed.
async fn probe_decider(config: &Config, results: &mut Vec<ProbeResult>) {
    match config.decider.kind {
        DeciderKind::Off => results.push(passed(
            "decider",
            "skipped (decider kind is off; the planner picks every action)",
            Duration::ZERO,
        )),
        DeciderKind::Chat => probe_chat_decider(config, results).await,
        DeciderKind::Valen => probe_valen(config, results).await,
    }
}

/// One real request through the chat decider: one yes/no question must come
/// back as a probability between 0 and 1.
async fn probe_chat_decider(config: &Config, results: &mut Vec<ProbeResult>) {
    const NAME: &str = "decider: chat answer";
    let client = match ChatClient::new(&config.planner) {
        Ok(client) => client,
        Err(error) => {
            results.push(fail(NAME, Duration::ZERO, &error, CHAT_SETTING));
            return;
        }
    };
    let decider = ChatDecider::new(Arc::new(client));
    let request = chat_probe_request(Arc::new(decider_image()));
    let started = Instant::now();
    let response = match decider.decide(request).await {
        Ok(response) => response,
        Err(error) => {
            results.push(fail(NAME, started.elapsed(), &error, CHAT_SETTING));
            return;
        }
    };
    let latency = response.latency;
    match yes_no_probability(&response.answers, PRESENT_QUESTION) {
        Some(probability) => {
            let detail = format!(
                "probability={probability:.3}; prompt_tokens={}, completion_tokens={}, cached_tokens={}",
                response.usage.prompt_tokens,
                response.usage.completion_tokens,
                response.usage.cached_tokens
            );
            results.push(passed(NAME, detail, latency));
        }
        None => {
            results.push(fail(NAME, latency, "not a probability", CHAT_SETTING));
        }
    }
}

/// One real Valen request with the probe image and both questions. The table
/// gets one row per question, so a wrong answer on one still shows the other.
async fn probe_valen(config: &Config, results: &mut Vec<ProbeResult>) {
    const YES_NO: &str = "valen: yes/no probability";
    const LOCATE: &str = "valen: locate point";
    let decider = match ValenDecider::new(&config.decider) {
        Ok(decider) => decider,
        Err(error) => {
            for name in [YES_NO, LOCATE] {
                results.push(fail(name, Duration::ZERO, &error, DECIDER_SETTING));
            }
            return;
        }
    };
    let request = valen_probe_request(Arc::new(decider_image()));
    let started = Instant::now();
    let response = match decider.decide(request).await {
        Ok(response) => response,
        Err(error) => {
            let latency = started.elapsed();
            for name in [YES_NO, LOCATE] {
                results.push(fail(name, latency, &error, DECIDER_SETTING));
            }
            return;
        }
    };
    let latency = response.latency;
    match yes_no_probability(&response.answers, PRESENT_QUESTION) {
        Some(probability) => {
            let detail = format!("probability={probability:.3}");
            results.push(passed(YES_NO, detail, latency));
        }
        None => results.push(fail(YES_NO, latency, "not a probability", DECIDER_SETTING)),
    }
    match located_point(&response.answers, LOCATE_QUESTION) {
        Some(point) if inside_square(point.x, point.y) => {
            let detail = format!("point=({:.3}, {:.3})", point.x, point.y);
            results.push(passed(LOCATE, detail, latency));
        }
        Some(point) => {
            let detail = format!(
                "the point ({:.3}, {:.3}) is outside the square",
                point.x, point.y
            );
            results.push(fail(LOCATE, latency, detail, DECIDER_SETTING));
        }
        None => results.push(fail(LOCATE, latency, "not a point", DECIDER_SETTING)),
    }
}

/// The voice check only runs when voice is enabled; a disabled voice is
/// skipped, not failed.
async fn probe_voice(config: &Config, results: &mut Vec<ProbeResult>) {
    const NAME: &str = "voice: session handshake";
    if !config.voice.enabled {
        results.push(passed(NAME, "skipped (voice is off)", Duration::ZERO));
        return;
    }
    let started = Instant::now();
    match VoiceClient::connect(&config.voice).await {
        // Dropping the session ends it; the check is the connect itself.
        Ok(_session) => {
            let detail = "the WebSocket opened and the session handshake completed";
            results.push(passed(NAME, detail, started.elapsed()));
        }
        Err(error) => results.push(fail(NAME, started.elapsed(), &error, VOICE_SETTING)),
    }
}

/// A passing check; a skipped check reads alike.
fn passed(name: &str, detail: impl Display, latency: Duration) -> ProbeResult {
    ProbeResult {
        name: name.into(),
        ok: true,
        detail: detail.to_string(),
        latency,
    }
}

/// A failed check: the reason plus the setting to fix.
fn fail(name: &str, latency: Duration, detail: impl Display, setting: &str) -> ProbeResult {
    ProbeResult {
        name: name.into(),
        ok: false,
        detail: format!("{detail}. Check {setting}."),
        latency,
    }
}

/// The probability of a yes/no answer, when the answer is one between 0 and 1.
fn yes_no_probability(answers: &BTreeMap<String, Answer>, name: &str) -> Option<f64> {
    match answers.get(name) {
        Some(Answer::YesNo { probability }) if (0.0..=1.0).contains(probability) => {
            Some(*probability)
        }
        _ => None,
    }
}

/// The located point, when the answer is a Locate with a point between 0 and 1.
fn located_point(answers: &BTreeMap<String, Answer>, name: &str) -> Option<NormPoint> {
    match answers.get(name) {
        Some(Answer::Locate { point, .. })
            if (0.0..=1.0).contains(&point.x) && (0.0..=1.0).contains(&point.y) =>
        {
            Some(*point)
        }
        _ => None,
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

fn present_question() -> Question {
    Question {
        name: PRESENT_QUESTION.into(),
        instructions: "Is the solid red square present?".into(),
        kind: QuestionKind::YesNo {
            when_true: Some("The red square is visible.".into()),
            when_false: Some("The red square is not visible.".into()),
        },
    }
}

fn valen_probe_request(image: Arc<RgbImage>) -> DecisionRequest {
    DecisionRequest {
        image,
        state: PROBE_STATE.into(),
        questions: vec![
            present_question(),
            Question {
                name: LOCATE_QUESTION.into(),
                instructions: "Where is the solid red square? Give its centre as a point with x and y between 0 and 1.".into(),
                kind: QuestionKind::Locate,
            },
        ],
    }
}

fn chat_probe_request(image: Arc<RgbImage>) -> DecisionRequest {
    DecisionRequest {
        image,
        state: PROBE_STATE.into(),
        questions: vec![present_question()],
    }
}

/// The planner screenshot: a blue rectangle whose centre is (750, 250) on the
/// model scale.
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

/// A small image for the decider checks: a red square on white. The square
/// covers pixels 30..90, so it covers the fractions 0.25 to 0.75 on both axes.
fn decider_image() -> RgbImage {
    let mut image = RgbImage::from_pixel(120, 120, Rgb([255, 255, 255]));
    for y in 30..90 {
        for x in 30..90 {
            image.put_pixel(x, y, Rgb([255, 0, 0]));
        }
    }
    image
}

/// A point the probe accepts: inside the red square drawn above.
fn inside_square(x: f64, y: f64) -> bool {
    (0.25..=0.75).contains(&x) && (0.25..=0.75).contains(&y)
}
