//! Part A: the queued steps of one planner answer, and the code checks
//! each one passes before it may run. No model is involved here: every
//! check is pixel arithmetic, a ledger comparison or the engine's own word
//! check, so a queued step costs nothing to verify.

use agent_types::{Action, NormPoint, ScreenSize};
use image::RgbImage;
use serde_json::{Value, json};

use crate::{
    direct,
    ledger::Ledger,
    policy::{LastAction, Step, action_point, last_action_changed},
    safety::is_risky,
    screen_diff,
};

/// The most steps one answer may queue.
pub(crate) const MAX_QUEUE: usize = 3;

/// The action kinds a queued step may carry: pointing and typing only. A
/// queued step never scrolls, never waits, never ends the run and never
/// asks the user.
const ALLOWED_ACTIONS: [&str; 3] = ["click", "type", "hover"];

/// The fields a queued item may carry. Anything else means the answer is
/// malformed, and the whole list is dropped.
const ITEM_FIELDS: [&str; 7] = ["action", "target", "x", "y", "text", "replace", "submit"];

/// The spot around a queued point: 5% of the width and 3% of the height on
/// each side, so it means the same at any resolution.
const SPOT_X_RADIUS: f64 = 0.05;
const SPOT_Y_RADIUS: f64 = 0.03;
/// Fraction of 8x8 blocks in the spot that may clearly differ between the
/// planner's picture and the current one. An open popup changes the spot,
/// so it is covered by this.
const SPOT_MAX_CHANGED: f64 = 0.01;

/// One queued step: the action exactly as DirectPolicy parses it, with the
/// answer's own coordinates, and the point the screen check looks at.
#[derive(Debug)]
pub(crate) struct QueuedStep {
    pub step: Step,
    pub point: NormPoint,
}

/// What one queue check needs, all of it from the current turn.
pub(crate) struct CheckInput<'a> {
    /// The action and target the last answer returned.
    pub returned: Option<(&'a Action, &'a str)>,
    /// The engine's record of the last action it ran.
    pub last: Option<&'a LastAction>,
    /// The planner's screenshot for the queued steps.
    pub planned: Option<&'a RgbImage>,
    /// The current screenshot.
    pub now: &'a RgbImage,
    /// The queued step at the head of the queue.
    pub queued: &'a QueuedStep,
    /// The whole ledger, with the length it had when the queue was built.
    pub ledger: &'a Ledger,
    pub ledger_len: usize,
}

/// The outcome of one queue check: run the step, or drop the whole queue
/// for the named reason.
#[derive(Debug)]
pub(crate) enum Check {
    Run,
    Drop(&'static str),
}

/// The checks, in the order the task lists them. Any failure drops the
/// whole queue: a half-trusted plan is no plan at all, and the planner is
/// asked again with the new picture.
pub(crate) fn check(input: &CheckInput) -> Check {
    // 1. The last action must be the one this policy returned, it must
    //    have run, and it must have changed the screen. A hover is the
    //    one action allowed to leave the screen as it was.
    let (Some((action, target)), Some(last)) = (input.returned, input.last) else {
        return Check::Drop("last_action_not_run");
    };
    if last.action != *action || last.target != target {
        return Check::Drop("last_action_not_run");
    }
    if !matches!(last.action, Action::Hover { .. }) && !last_action_changed(last) {
        return Check::Drop("action_changed_nothing");
    }
    // 2. No refusal, skip or interruption since the queue was built. The
    //    prefixes are the ones replay/executor.rs compares. A correction
    //    never reaches here: the caller drops the queue before this.
    let lines = input.ledger.lines();
    let new_lines = if lines.len() >= input.ledger_len {
        &lines[input.ledger_len..]
    } else {
        // The ledger was compacted or rebuilt in place; the queue was
        // decided on lines that no longer exist.
        return Check::Drop("ledger_compacted");
    };
    if new_lines.iter().any(|line| {
        line.starts_with("The user refused:")
            || line.starts_with("Skipped ")
            || line.starts_with("Typing interrupted")
            || line.starts_with("Fill interrupted")
    }) {
        return Check::Drop("refused_or_skipped");
    }
    // 3. The picture around the queued point must be the same as in the
    //    planner's screenshot, and the spot must not be an empty,
    //    one-coloured area.
    let Some(planned) = input.planned else {
        return Check::Drop("planner_picture_missing");
    };
    if spot_changed(planned, input.now, input.queued.point) {
        return Check::Drop("spot_changed");
    }
    if spot_blank(input.now, input.queued.point) {
        return Check::Drop("spot_blank");
    }
    // 4. The step must not be risky by the engine's own word check, so a
    //    send, pay, delete or submit step never runs from the queue.
    let (step_action, step_target) = match &input.queued.step {
        Step::Act { action, target, .. } => (action, target.as_str()),
        // The parser only stores actions; this guards a mismatch.
        Step::Done { .. } | Step::AskUser { .. } => {
            return Check::Drop("queued_step_not_an_action");
        }
    };
    if is_risky(step_target, step_action) {
        return Check::Drop("risky_step");
    }
    Check::Run
}

/// The `then` item schema: the action fields a queued step carries, and
/// nothing else. Strict servers need every key present, so all are
/// required; the parser drops an item that carries anything else.
#[must_use]
pub(crate) fn then_schema() -> Value {
    json!({
        "type": "array",
        "maxItems": MAX_QUEUE,
        "items": {
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ALLOWED_ACTIONS },
                "target": { "type": "string" },
                "x": { "type": "integer" },
                "y": { "type": "integer" },
                "text": { "type": "string" },
                "replace": { "type": "boolean" },
                "submit": { "type": "boolean" }
            },
            "required": ITEM_FIELDS,
            "additionalProperties": false
        }
    })
}

/// Reads the `then` list. A missing, null or non-array value means none.
/// More steps than allowed, or one malformed item, drops the whole list:
/// the first action of the answer still runs, and the run never fails over
/// the queue.
pub(crate) fn parse_then(value: &Value) -> Vec<QueuedStep> {
    let Some(items) = value.get("then").and_then(Value::as_array) else {
        return Vec::new();
    };
    if items.len() > MAX_QUEUE {
        return Vec::new();
    }
    let mut queue = Vec::with_capacity(items.len());
    for item in items {
        match parse_item(item) {
            Some(step) => queue.push(step),
            None => return Vec::new(),
        }
    }
    queue
}

fn parse_item(item: &Value) -> Option<QueuedStep> {
    let object = item.as_object()?;
    if object
        .keys()
        .any(|key| !ITEM_FIELDS.contains(&key.as_str()))
    {
        return None;
    }
    let name = item.get("action").and_then(Value::as_str)?;
    if !ALLOWED_ACTIONS.contains(&name) {
        return None;
    }
    let mut answer = item.clone();
    let answer_object = answer.as_object_mut()?;
    // Placeholders keep the direct parser total: it requires the fields a
    // queued item never carries. The answer's own x and y stay as they
    // are; a missing pair falls back to the corner, like every default.
    answer_object.entry("seen".to_owned()).or_insert(json!(""));
    answer_object
        .entry("progress".to_owned())
        .or_insert(json!(""));
    answer_object.entry("amount".to_owned()).or_insert(json!(0));
    answer_object
        .entry("risky".to_owned())
        .or_insert(json!(false));
    answer_object
        .entry("why_risky".to_owned())
        .or_insert(json!(""));
    answer_object.entry("text".to_owned()).or_insert(json!(""));
    answer_object
        .entry("replace".to_owned())
        .or_insert(json!(false));
    answer_object
        .entry("submit".to_owned())
        .or_insert(json!(false));
    answer_object.entry("x".to_owned()).or_insert(json!(0));
    answer_object.entry("y".to_owned()).or_insert(json!(0));
    let step = direct::parse_step_value(&answer).ok()?;
    let (action, target) = match &step {
        Step::Act { action, target, .. } => (action.clone(), target.clone()),
        // The name check above already dropped done and ask_user; this
        // guards a prose answer with a mismatched name.
        Step::Done { .. } | Step::AskUser { .. } => return None,
    };
    if target.trim().is_empty() {
        return None;
    }
    let point = action_point(&action)?;
    Some(QueuedStep { step, point })
}

/// Whether the spot around `at` changed clearly between the planner's
/// picture and the current one.
fn spot_changed(planned: &RgbImage, now: &RgbImage, at: NormPoint) -> bool {
    screen_diff::changed_fraction(&crop(planned, at), &crop(now, at)) >= SPOT_MAX_CHANGED
}

/// Whether the spot around `at` is an empty, one-coloured area: nothing
/// to point at, so a queued step there would be a guess.
fn spot_blank(now: &RgbImage, at: NormPoint) -> bool {
    if now.width() == 0 || now.height() == 0 {
        return true;
    }
    let spot = crop(now, at);
    let first = spot.get_pixel(0, 0);
    spot.pixels().all(|pixel| pixel == first)
}

/// The spot around `at`, copied out of `image`: 5% of the width and 3% of
/// the height on each side.
fn crop(image: &RgbImage, at: NormPoint) -> RgbImage {
    let size = ScreenSize {
        width: image.width(),
        height: image.height(),
    };
    let (cx, cy) = at.to_pixels(size);
    let rx = pixel_radius(SPOT_X_RADIUS, image.width());
    let ry = pixel_radius(SPOT_Y_RADIUS, image.height());
    let x1 = cx.saturating_sub(rx);
    let y1 = cy.saturating_sub(ry);
    let x2 = (cx + rx + 1).min(image.width());
    let y2 = (cy + ry + 1).min(image.height());
    let mut spot = RgbImage::new(x2 - x1, y2 - y1);
    for y in y1..y2 {
        for x in x1..x2 {
            spot.put_pixel(x - x1, y - y1, *image.get_pixel(x, y));
        }
    }
    spot
}

/// The pixel radius a fraction of one screen side gives, computed the way
/// `screen_diff` computes its own, so the spot matches the engine's
/// regions at every resolution.
fn pixel_radius(radius: f64, length: u32) -> u32 {
    if length == 0 || radius.is_nan() || radius <= 0.0 {
        return 0;
    }
    if radius.is_infinite() {
        return length;
    }
    let pixels = (radius * f64::from(length)).round();
    if pixels >= f64::from(length) {
        length
    } else {
        pixels as u32
    }
}
