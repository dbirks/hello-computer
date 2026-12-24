//! Valen aim: the planner decides, the decision model aims.
//!
//! One planner model recorded 11 of its 128 actions changing nothing,
//! because its clicks landed next to a narrow field. The fast decision
//! model is good at finding a named thing on the screen, so when
//! `[engine] valen_aim` is on, the direct and growing policies ask it ONE
//! batched question set on the step's own picture: is the target visible,
//! and where is it. The decision model's point replaces the planner's
//! point only when the target is clearly visible and the location is
//! confident; every other answer keeps the planner's point, and a failed,
//! missing or unreadable decision model never fails the run.
//!
//! The option needs a configured decider: without one it stays off, with
//! one warning. With the option off the policy makes the same requests,
//! records the same events and takes the same time as without this module.

use std::{fmt, sync::Arc};

use agent_types::{
    Action, Answer, Decider, DecisionRequest, DecisionResponse, NormPoint, Recorder, TraceEvent,
};

use crate::{
    direct::duration_millis,
    policy::{Step, StepContext, action_label, action_point},
    split::questions,
};

/// The visible probability the decision model must reach before its point
/// replaces the planner's.
pub(crate) const VISIBLE_MIN: f64 = 0.80;
/// The location confidence the decision model must reach before its point
/// replaces the planner's.
pub(crate) const CONFIDENCE_MIN: f64 = 0.60;
/// The fewest letters a target must hold, outside any round brackets, to
/// name something the decision model can look for.
pub(crate) const NAME_MIN_LETTERS: usize = 3;
/// Every reason the aim check records starts with this prefix; the bench
/// reads it through [`is_aim_reason`] to keep the records out of the
/// escalation score.
const REASON_PREFIX: &str = "aim_";

/// True for the reasons the aim check records. They say where the point of
/// an action came from; they are not an escalation to the planner, so the
/// bench keeps them out of the escalation score with this.
#[must_use]
pub fn is_aim_reason(reason: &str) -> bool {
    reason.starts_with(REASON_PREFIX)
}

/// The aim check of one `DirectPolicy` or `GrowingPolicy`: a decision
/// model and whether the option is on.
#[derive(Default)]
pub(crate) struct Aim {
    decider: Option<Arc<dyn Decider>>,
    enabled: bool,
}

impl fmt::Debug for Aim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Aim")
            .field("enabled", &self.enabled)
            .finish()
    }
}

impl Aim {
    /// Builds the aim check. The option needs a decision model: without one
    /// it stays off, with one warning, and the policy runs as before.
    pub(crate) fn new(decider: Option<Arc<dyn Decider>>, enabled: bool) -> Self {
        if enabled && decider.is_none() {
            tracing::warn!(
                "[engine] valen_aim is on but no [decider] is configured; the aim check stays off"
            );
        }
        Self {
            enabled: enabled && decider.is_some(),
            decider,
        }
    }

    /// Whether the check really runs: the option on and a decision model
    /// configured. [`Aim::new`] turns the option off when there is no
    /// decider, so this is the one answer to "is the check on?". The
    /// policies ask it to pick the answer schema their planner requests
    /// carry: with the check on, `target` must name the control, never
    /// hold a position, so the check can find the name on the screen.
    /// See [`crate::direct::next_action_schema_with_aim`].
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    /// One aim pass on a finished step: when the step is a click, fill or
    /// hover whose target names something, ask the decision model on the
    /// step's picture and replace the point when it saw the target clearly
    /// and located it well. Every other part of the step — action kind,
    /// button, count, text, `replace`, `submit`, target, note, risk — stays
    /// as it is, and so does every step the pass does not aim at. A check
    /// that fails keeps the planner's point; the run never fails on it.
    pub(crate) async fn refine(
        &self,
        mut step: Step,
        ctx: &StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Step {
        // Off — or on without a decision model, which `new` turns off —
        // the step is exactly the one without the check: no call, no
        // event, no wait.
        if !self.enabled {
            return step;
        }
        let Some(decider) = self.decider.as_ref() else {
            return step;
        };
        // The three actions the aim can move, with what the pass needs of
        // them: the planner's point and the target it named. Everything
        // else returns the step untouched, without any event.
        let (action, target, from) = if let Step::Act { action, target, .. } = &step
            && is_aimable(action)
        {
            (
                action.clone(),
                target.clone(),
                action_point(action).unwrap_or(NormPoint::new(0.0, 0.0)),
            )
        } else {
            return step;
        };
        let Some(name) = named_target(&target) else {
            record_kept(recorder, ctx.tick, "no_name");
            return step;
        };
        match decider.decide(request(ctx, &action, &name)).await {
            Err(error) => {
                // A timeout or an error of the decision model never fails
                // the run: the planner's point stays.
                tracing::warn!("the aim check failed: {error}");
                record_kept(recorder, ctx.tick, "decider_error");
            }
            Ok(response) => {
                recorder.record(&TraceEvent::DeciderTick {
                    tick: ctx.tick,
                    answers: response.answers.clone(),
                    latency_ms: duration_millis(response.latency),
                    usage: response.usage,
                });
                match interpret(&response) {
                    Ok(point) => {
                        let moved = distance_thousandths(from, point);
                        if let Step::Act { action, .. } = &mut step {
                            *action = moved_action(action, point);
                        }
                        recorder.record(&TraceEvent::Escalation {
                            tick: ctx.tick,
                            reason: format!("{REASON_PREFIX}moved ({moved})"),
                        });
                    }
                    Err(reason) => record_kept(recorder, ctx.tick, reason),
                }
            }
        }
        step
    }
}

/// The one batched question set of the aim check, on the step's own
/// picture: is the named target visible, and where is it. The wording is
/// the one split and replay already use.
fn request(ctx: &StepContext<'_>, action: &Action, name: &str) -> DecisionRequest {
    let window = ctx
        .window
        .map(|window| window.title.as_str())
        .unwrap_or("unknown");
    DecisionRequest {
        image: Arc::clone(&ctx.frame.image),
        state: format!(
            "Goal: {}\nWindow: {}\nStep: {} on \"{}\"",
            ctx.goal,
            window,
            action_label(action),
            name
        ),
        questions: vec![
            questions::visibility_question("visible", name),
            questions::location_question("where", name),
        ],
    }
}

/// The point the decision model points at, when it saw the target clearly
/// (`VISIBLE_MIN`) and located it well (`CONFIDENCE_MIN`). The `Err` is the
/// reason the point stays with the planner: `not_visible`, `low_confidence`
/// or `decider_error` when an answer could not be read.
fn interpret(response: &DecisionResponse) -> Result<NormPoint, &'static str> {
    let visible = questions::probability(response, "visible").map_err(|_| "decider_error")?;
    if visible < VISIBLE_MIN {
        return Err("not_visible");
    }
    let Answer::Locate {
        point, confidence, ..
    } = questions::answer(response, "where").map_err(|_| "decider_error")?
    else {
        return Err("decider_error");
    };
    if !point.x.is_finite() || !point.y.is_finite() {
        return Err("decider_error");
    }
    let confidence = questions::unit(*confidence, "where").map_err(|_| "decider_error")?;
    if confidence < CONFIDENCE_MIN {
        return Err("low_confidence");
    }
    Ok(*point)
}

/// The name a target gives the decision model, when it names something.
///
/// Everything in round brackets goes first — the planner often appends the
/// point it chose, as in `Send button (1000, 555)` — and the name that is
/// sent is what is left of the target, trimmed: `Send button`. The target
/// names something when at least [`NAME_MIN_LETTERS`] letters stay after
/// the brackets are gone; digits, commas and spaces are no letters, so a
/// target of only numbers and coordinates, like `(800, 550)`, names
/// nothing and returns `None`.
pub(crate) fn named_target(target: &str) -> Option<String> {
    let outside = without_brackets(target);
    let letters = outside.chars().filter(|ch| ch.is_alphabetic()).count();
    (letters >= NAME_MIN_LETTERS).then(|| outside.trim().to_owned())
}

/// The text with every round-bracketed group removed, brackets and all. A
/// stray `)` is dropped; text after an unclosed `(` goes with it, because
/// where the group ends is unknown.
fn without_brackets(target: &str) -> String {
    let mut out = String::with_capacity(target.len());
    let mut depth = 0usize;
    for ch in target.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

/// The same action at a new point: a click keeps its button and count, a
/// fill keeps its text and its two flags. Anything else comes back as it
/// is; only the three aimed actions reach this.
fn moved_action(action: &Action, point: NormPoint) -> Action {
    match action {
        Action::Click { button, count, .. } => Action::Click {
            at: point,
            button: *button,
            count: *count,
        },
        Action::Hover { .. } => Action::Hover { at: point },
        Action::Fill {
            text,
            replace,
            submit,
            ..
        } => Action::Fill {
            at: point,
            text: text.clone(),
            replace: *replace,
            submit: *submit,
        },
        other => other.clone(),
    }
}

/// The distance between the two points in thousandths of the screen, as a
/// whole number: the straight-line distance of the two coordinate
/// differences, each times 1000. Both points are fractions of the screen,
/// so the result is at most about 1415 and the cast cannot overflow.
fn distance_thousandths(from: NormPoint, to: NormPoint) -> u32 {
    let dx = (from.x - to.x) * 1000.0;
    let dy = (from.y - to.y) * 1000.0;
    (dx * dx + dy * dy).sqrt().round() as u32
}

/// Records why the planner's point stayed.
fn record_kept(recorder: &dyn Recorder, tick: u32, reason: &str) {
    recorder.record(&TraceEvent::Escalation {
        tick,
        reason: format!("{REASON_PREFIX}kept ({reason})"),
    });
}

/// Whether an action carries a point the aim check may move: a click of
/// any button or count, a fill and a hover. Scrolls, key presses, waits
/// and the two endings do not take part.
pub(crate) fn is_aimable(action: &Action) -> bool {
    matches!(
        action,
        Action::Click { .. } | Action::Fill { .. } | Action::Hover { .. }
    )
}
