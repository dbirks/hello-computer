//! The planner answer: the DirectPolicy answer plus a short `then` list.

use agent_types::{Action, ChatResponse, ModelError, NormPoint};
use serde_json::{Value, json};

use crate::{direct, ledger::Ledger, policy::Step};

use super::schema::validate_shape;

/// The DirectPolicy prompt, byte for byte, plus the follow-up instructions.
/// Built with `concat!` from the direct prompt itself, so every later change
/// to the direct prompt reaches both policies. A test pins the prefix.
pub const SYSTEM_PROMPT: &str = concat!(
    crate::planner_instructions!(),
    "\n\nIn `then` you may list up to four follow-up steps that can be done without looking at the screen again; each has one action and one visible target, plus `expect` (what must be visible before doing it), `risky`, and `text` or `amount` when the action needs them. Only list follow-ups you are sure of; filling several visible fields of a form one after the other is a good example. An empty `then` list is fine."
);

/// The planner may never list more follow-ups than this.
pub(crate) const MAX_FOLLOW_UPS: usize = 4;

/// One follow-up step the planner is sure about.
#[derive(Debug, Clone)]
pub(crate) struct FollowUp {
    /// The action exactly as DirectPolicy parses it. Actions that use a
    /// point carry placeholder coordinates; the run replaces them with the
    /// decider's located point before the action executes.
    pub action: Action,
    pub target: String,
    /// True when the planner marked the step risky; the executor drops
    /// these before the decider ever sees them.
    pub risky: bool,
    /// The model's sentence about what the risky action will do. Risky
    /// follow-ups never run, so this only ever travels with the planner's
    /// own action; it is kept here because the direct parser fills it in.
    pub why_risky: String,
    /// Which parts of the goal are still not done, exactly as the direct
    /// parser reads it from the follow-up's answer. Follow-up items carry
    /// no `left` of their own in the schema, so this is empty in practice;
    /// it travels with the step so the engine can record it either way.
    pub left: String,
    /// The planner's follow-up answer without `expect`, with placeholder
    /// coordinates. The run rebuilds the action from it through the direct
    /// parser, so a new action kind or field needs no change here.
    answer: Value,
    /// What must be visible on the screen before this step runs.
    pub expect: String,
}

impl FollowUp {
    /// Builds the action to run. `point` is the decider's located point; the
    /// gate only supplies one for actions that use a point, and this method
    /// errors on any mismatch rather than guessing a coordinate.
    pub(crate) fn step(&self, point: Option<NormPoint>) -> Result<Step, ModelError> {
        if !self.uses_point() {
            // The gate supplies a point only for actions that use one.
            return Ok(Step::Act {
                action: self.action.clone(),
                target: self.target.clone(),
                note: None,
                risk: self.risky,
                why_risky: self.why_risky.clone(),
                left: self.left.clone(),
            });
        }
        let Some(point) = point else {
            return Err(ModelError::BadResponse(
                "follow-up needs a located point but the decider returned none".into(),
            ));
        };
        let mut answer = self.answer.clone();
        let Some(object) = answer.as_object_mut() else {
            // parse_follow_up only stores objects; this branch cannot run.
            return Err(ModelError::BadResponse(
                "follow-up answer is not an object".into(),
            ));
        };
        object.insert("x".into(), json!(thousandths(point.x)));
        object.insert("y".into(), json!(thousandths(point.y)));
        direct::parse_step_value(&answer)
    }

    /// True when the action acts at a point, so the decider must locate the
    /// target and the run acts at the located point.
    pub(crate) fn uses_point(&self) -> bool {
        crate::policy::action_point(&self.action).is_some()
    }

    /// True when the decider should also ask whether the control looks
    /// destructive. A click always can: it may send, delete, pay or submit.
    /// A fill only when it submits; typing text into a field cannot.
    pub(crate) fn asks_destructive(&self) -> bool {
        match &self.action {
            Action::Click { .. } => true,
            Action::Fill { submit, .. } => *submit,
            _ => false,
        }
    }
}

/// The model-facing coordinate scale: 0 to 1000 on both axes. A NormPoint
/// is clamped to 0..=1, so this cannot overflow an i64.
fn thousandths(value: f64) -> i64 {
    (value * 1000.0).round() as i64
}

/// The follow-ups still to run, in planner order.
#[derive(Debug, Default)]
pub(crate) struct PlanState {
    pub follow_ups: Vec<FollowUp>,
}

#[derive(Debug)]
pub(crate) enum PlannerOutcome {
    Act {
        step: Step,
        follow_ups: Vec<FollowUp>,
    },
    Done {
        message: String,
        left: String,
    },
    AskUser {
        question: String,
        left: String,
    },
}

pub(crate) fn parse_response(response: &ChatResponse) -> Result<PlannerOutcome, ModelError> {
    let value = match &response.json {
        Some(value) => value.clone(),
        None => direct::response_json(&response.text)?,
    };
    validate_shape(&value)?;
    let follow_ups = parse_then(&value)?;
    // DirectPolicy parsing sees the answer without `then`, so the main action
    // is validated exactly as in the single-model policy.
    let mut action_value = value;
    if let Some(object) = action_value.as_object_mut() {
        object.remove("then");
    }
    let step = direct::parse_step_value(&action_value)?;
    Ok(match step {
        Step::Act { .. } => PlannerOutcome::Act { step, follow_ups },
        // done and ask_user end the run, so any follow-ups are dropped. The
        // left list travels with them: the engine decides whether a done
        // with something left really ends the run.
        Step::Done { message, left } => PlannerOutcome::Done { message, left },
        Step::AskUser { question, left } => PlannerOutcome::AskUser { question, left },
    })
}

fn parse_then(value: &Value) -> Result<Vec<FollowUp>, ModelError> {
    let Some(items) = value.get("then").and_then(Value::as_array) else {
        // A strict server sends an empty array; null is accepted as empty.
        return Ok(Vec::new());
    };
    if items.len() > MAX_FOLLOW_UPS {
        return Err(ModelError::BadResponse(format!(
            "planner must return at most {MAX_FOLLOW_UPS} follow-ups"
        )));
    }
    items.iter().map(parse_follow_up).collect()
}

fn parse_follow_up(value: &Value) -> Result<FollowUp, ModelError> {
    // `expect` is the one field a follow-up carries that the direct answer
    // does not; everything else goes through DirectPolicy's own parser, so
    // a follow-up accepts exactly what the direct policy accepts.
    let expect = value
        .get("expect")
        .and_then(Value::as_str)
        .filter(|expect| !expect.trim().is_empty())
        .ok_or_else(|| ModelError::BadResponse("follow-up expect cannot be empty".into()))?
        .to_owned();
    let mut answer = value.clone();
    let Some(object) = answer.as_object_mut() else {
        return Err(ModelError::BadResponse("follow-up is not an object".into()));
    };
    object.remove("expect");
    // A follow-up carries no coordinates of its own: the decider locates the
    // target at run time. Placeholders keep the direct parser total; the run
    // rebuilds the action with the located point before it executes.
    object.entry("seen".to_owned()).or_insert(json!(""));
    object.entry("progress".to_owned()).or_insert(json!(""));
    object.entry("x".to_owned()).or_insert(json!(0));
    object.entry("y".to_owned()).or_insert(json!(0));
    let step = direct::parse_step_value(&answer)?;
    let (action, target, risky, why_risky, left) = match &step {
        Step::Act {
            action,
            target,
            risk,
            why_risky,
            left,
            ..
        } => (
            action.clone(),
            target.clone(),
            *risk,
            why_risky.clone(),
            left.clone(),
        ),
        // The schema keeps done and ask_user out of the follow-up enum; this
        // guards prose answers. Only a planner call that saw the current
        // screen may end the run.
        Step::Done { .. } | Step::AskUser { .. } => {
            return Err(ModelError::BadResponse(
                "follow-ups cannot end the run".into(),
            ));
        }
    };
    // A wait has nothing to cover or locate, so it may carry no target;
    // every other action needs one the decider can ask about.
    if !matches!(action, Action::Wait { .. }) && target.trim().is_empty() {
        return Err(ModelError::BadResponse(
            "follow-up target cannot be empty".into(),
        ));
    }
    Ok(FollowUp {
        action,
        target,
        risky,
        why_risky,
        left,
        answer,
        expect,
    })
}

/// The `UserUpdate:` lines currently in the ledger. Comparing this list with
/// the one seen at the last planner call detects a user correction.
pub(crate) fn user_updates(ledger: &Ledger) -> Vec<String> {
    ledger
        .lines()
        .iter()
        .filter(|line| line.starts_with("UserUpdate:"))
        .cloned()
        .collect()
}
