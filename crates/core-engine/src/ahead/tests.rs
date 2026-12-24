// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

mod checks;
mod fakes;
mod flow;
mod flow_drop;
mod flow_end;
mod parts;

use std::{sync::Arc, time::Duration};

use agent_types::{
    Action, Answer, ChatResponse, DecisionResponse, Effort, Frame, NormPoint, ScreenSize, Usage,
};
use image::{Rgb, RgbImage};
use serde_json::{Value, json};

use crate::{
    Ledger,
    policy::{LastAction, Step, StepContext},
};

/// The goal every test run carries, in the context helper below.
pub(super) const GOAL: &str = "Fill the contact form";

/// The three field points of the form tests.
pub(super) fn marks() -> [NormPoint; 3] {
    [
        NormPoint::new(0.1, 0.1),
        NormPoint::new(0.2, 0.2),
        NormPoint::new(0.3, 0.3),
    ]
}

/// A frame around one image.
pub(super) fn frame(image: RgbImage) -> Frame {
    Frame {
        image: Arc::new(image),
        capture_time: Duration::ZERO,
    }
}

/// A 64x64 black screen with a white mark centred on each given fraction,
/// so every marked spot is a non-blank area and unmarked spots are blank.
pub(super) fn marked_screen(marks: &[NormPoint]) -> RgbImage {
    let mut image = RgbImage::from_pixel(64, 64, Rgb([0, 0, 0]));
    let size = ScreenSize {
        width: 64,
        height: 64,
    };
    for mark in marks {
        let (cx, cy) = mark.to_pixels(size);
        for y in cy.saturating_sub(2)..(cy + 2).min(64) {
            for x in cx.saturating_sub(2)..(cx + 2).min(64) {
                image.put_pixel(x, y, Rgb([255, 255, 255]));
            }
        }
    }
    image
}

/// Paints the spot around a fraction white, the way an open popup would.
pub(super) fn cover_spot(image: &mut RgbImage, at: NormPoint) {
    let size = ScreenSize {
        width: image.width(),
        height: image.height(),
    };
    let (cx, cy) = at.to_pixels(size);
    for y in cy.saturating_sub(4)..(cy + 5).min(image.height()) {
        for x in cx.saturating_sub(6)..(cx + 7).min(image.width()) {
            image.put_pixel(x, y, Rgb([255, 255, 255]));
        }
    }
}

/// One queued item: the fields the `then` schema carries.
pub(super) fn queued(action: &str, target: &str, x: i64, y: i64, text: &str) -> Value {
    json!({
        "action": action,
        "target": target,
        "x": x,
        "y": y,
        "text": text,
        "replace": true,
        "submit": false
    })
}

/// A full planner answer: the direct fields for one action, plus `then`
/// and `proof`.
#[allow(clippy::too_many_arguments)] // the answer carries every field the schema asks for
pub(super) fn planner_answer(
    action: &str,
    target: &str,
    x: i64,
    y: i64,
    text: &str,
    then: Value,
    proof: &str,
) -> ChatResponse {
    planner_response(json!({
        "seen": "screen sentence",
        "progress": "",
        "action": action,
        "target": target,
        "x": x,
        "y": y,
        "text": text,
        "amount": 0,
        "why_risky": "",
        "risky": false,
        "then": then,
        "proof": proof
    }))
}

pub(super) fn planner_response(value: Value) -> ChatResponse {
    ChatResponse {
        text: value.to_string(),
        json: Some(value),
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

pub(super) fn decision(answers: Vec<(&str, Answer)>) -> DecisionResponse {
    DecisionResponse {
        answers: answers
            .into_iter()
            .map(|(name, answer)| (name.to_owned(), answer))
            .collect(),
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

/// The end check's three answers in one decision.
pub(super) fn end_decision(proof: f64, failed: f64, open: f64) -> DecisionResponse {
    let yes = |probability| Answer::YesNo { probability };
    decision(vec![
        ("proof", yes(proof)),
        ("failed", yes(failed)),
        ("open", yes(open)),
    ])
}

/// One turn's context, with the goal every test run carries.
pub(super) fn context<'a>(
    ledger: &'a Ledger,
    frame: &'a Frame,
    last: Option<&'a LastAction>,
    tick: u32,
) -> StepContext<'a> {
    StepContext {
        goal: GOAL,
        ledger,
        frame,
        window: None,
        tick,
        last,
        effort: Effort::Low,
        turn_limit: None,
    }
}

/// The ledger with the given lines, for the correction and refusal tests.
pub(super) fn ledger_with(lines: &[&str]) -> Ledger {
    let mut ledger = Ledger::new();
    for line in lines {
        ledger.push(*line);
    }
    ledger
}

/// The engine's record of one returned step having run.
pub(super) fn last_for(step: &Step, changed: f64) -> LastAction {
    match step {
        Step::Act { action, target, .. } => {
            LastAction::new(action.clone(), target.clone(), changed)
        }
        other => panic!("expected an action, got {other:?}"),
    }
}

/// The action of a step, for the order assertions.
pub(super) fn action_of(step: &Step) -> Action {
    match step {
        Step::Act { action, .. } => action.clone(),
        other => panic!("expected an action, got {other:?}"),
    }
}
