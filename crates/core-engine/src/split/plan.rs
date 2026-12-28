//! The planner answer: the DirectPolicy answer plus a short `then` list.

use agent_types::{Action, ChatResponse, ModelError, NormPoint};
use serde_json::{Value, json};

use crate::{direct, policy::Step};

use super::schema::validate_shape;

/// The DirectPolicy prompt, byte for byte, plus the follow-up instructions.
/// Built with `concat!` from the direct prompt itself, so every later change
/// to the direct prompt reaches both policies. A test pins the prefix.
pub const SYSTEM_PROMPT: &str = concat!(
    crate::planner_instructions!(),
    "\n\nIn `then` you list up to four steps that come after your action. Your action runs first and `then` never repeats it. Prefer steps on the screen as it is now, or on a menu it opens: the fields of one form, an option and its button. After a step that loads a new page, plan further only if you are certain what the next page shows. Each step has one action, one visible target, and `expect`: the screen the step starts from, one thing you could point at, such as a heading, a button or an open menu. `expect` and `target` are at most 8 words. Each step is checked before it runs, so a step the screen does not match never runs and the run looks again instead. A follow-up also carries `risky`, and `text` or `amount` when the action needs them. Follow-ups cannot wait, end the run or ask the user.",
    "\n\n`otherwise` lists at most two things that could block a follow-up, and only when something on the screen now suggests one; otherwise it is an empty list. Each has `when`, what would be visible if the step cannot run as planned, such as \"a popup covers the page\", and one action with a target that removes it, such as clicking the popup's close button. Never risky, never typed text."
);

/// The planner may never list more follow-ups than this.
pub(crate) const MAX_FOLLOW_UPS: usize = 4;
/// The planner may never list more alternatives than this.
pub(crate) const MAX_ALTERNATIVES: usize = 2;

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

/// One thing that could block a follow-up, with the safe action that removes
/// it. Alternatives never carry text and are never risky: they only point at
/// a visible target, such as a popup's close button.
#[derive(Debug, Clone)]
pub(crate) struct Alternative {
    /// What would be visible if the follow-up cannot run as planned.
    pub when: String,
    /// The safe action, exactly as DirectPolicy parses it. Like follow-ups,
    /// it carries placeholder coordinates; the run replaces them with the
    /// decider's located point before the action executes.
    pub action: Action,
    pub target: String,
    /// The planner's alternative answer without `when`, with placeholder
    /// coordinates. The run rebuilds the action from it through the direct
    /// parser, so a new action kind or field needs no change here.
    answer: Value,
}

impl Alternative {
    /// Builds the action to run at the decider's located point. Every
    /// alternative acts at a point, so a missing point is an error rather
    /// than a guess.
    pub(crate) fn step(&self, point: Option<NormPoint>) -> Result<Step, ModelError> {
        let Some(point) = point else {
            return Err(ModelError::BadResponse(
                "alternative needs a located point but the decider returned none".into(),
            ));
        };
        let mut answer = self.answer.clone();
        let Some(object) = answer.as_object_mut() else {
            // parse_alternative only stores objects; this branch cannot run.
            return Err(ModelError::BadResponse(
                "alternative answer is not an object".into(),
            ));
        };
        object.insert("x".into(), json!(thousandths(point.x)));
        object.insert("y".into(), json!(thousandths(point.y)));
        direct::parse_step_value(&answer)
    }
}

/// The follow-ups still to run, in planner order, and the plan's
/// alternatives for what could block them.
#[derive(Debug, Default)]
pub(crate) struct PlanState {
    pub follow_ups: Vec<FollowUp>,
    /// The plan's alternatives, in planner order.
    pub alternatives: Vec<Alternative>,
    /// One flag per alternative: true once it has been carried out. An
    /// alternative runs at most once, so a later check cannot repeat it.
    pub alternative_used: Vec<bool>,
    /// Follow-ups executed from this plan so far, for the ledger wording.
    pub ran: usize,
}

#[derive(Debug)]
pub(crate) enum PlannerOutcome {
    Act {
        step: Step,
        follow_ups: Vec<FollowUp>,
        alternatives: Vec<Alternative>,
    },
    Done(String),
    AskUser(String),
}

pub(crate) fn parse_response(response: &ChatResponse) -> Result<PlannerOutcome, ModelError> {
    let value = match &response.json {
        Some(value) => value.clone(),
        None => direct::response_json(&response.text)?,
    };
    validate_shape(&value)?;
    parse_answer(value)
}

/// Parses an answer that passed the strict shape check, or a complete
/// prefix of one: the tail fields `then` and `otherwise` may be absent
/// while the first action is the only part that has arrived. The main
/// action goes through DirectPolicy's own parser either way, so the first
/// action parses exactly as the full answer would.
pub(crate) fn parse_answer(value: Value) -> Result<PlannerOutcome, ModelError> {
    // The main action is read first: a follow-up that repeats it would run
    // the same action twice in a row, and the repeat has nothing left to
    // do — the screen already shows the action's result, so clicking the
    // same target again changes nothing or undoes the first run.
    let main = (
        value.get("action").and_then(Value::as_str).unwrap_or(""),
        value.get("target").and_then(Value::as_str).unwrap_or(""),
        value.get("text").and_then(Value::as_str).unwrap_or(""),
    );
    let follow_ups = parse_then(&value, main)?;
    let alternatives = parse_otherwise(&value)?;
    // DirectPolicy parsing sees the answer without the split fields, so the
    // main action is validated exactly as in the single-model policy.
    let mut action_value = value;
    if let Some(object) = action_value.as_object_mut() {
        object.remove("then");
        object.remove("otherwise");
    }
    let step = direct::parse_step_value(&action_value)?;
    Ok(match step {
        Step::Act { .. } => PlannerOutcome::Act {
            step,
            follow_ups,
            alternatives,
        },
        // done and ask_user end the run, so any follow-ups are dropped.
        Step::Done { message } => PlannerOutcome::Done(message),
        Step::AskUser { question } => PlannerOutcome::AskUser(question),
        // The split policy never offers the action, so the direct parser
        // refuses it before here; the arm keeps the match whole.
        Step::UseTool { .. } => {
            return Err(ModelError::BadResponse(
                "action use_tool is not offered".into(),
            ));
        }
    })
}

fn parse_then(value: &Value, main: (&str, &str, &str)) -> Result<Vec<FollowUp>, ModelError> {
    let Some(items) = value.get("then").and_then(Value::as_array) else {
        // A strict server sends an array; a prose answer may send null or
        // miss the field, and both mean none.
        return Ok(Vec::new());
    };
    if items.len() > MAX_FOLLOW_UPS {
        return Err(ModelError::BadResponse(format!(
            "planner must return at most {MAX_FOLLOW_UPS} follow-ups"
        )));
    }
    let mut follow_ups = Vec::new();
    for item in items {
        // A follow-up that repeats the main action exactly is dropped, for
        // the reason given at the call site. An item that only looks like
        // a repeat — a different target or text — is kept; the rule is
        // exact repetition, nothing more.
        let name = item.get("action").and_then(Value::as_str).unwrap_or("");
        let target = item.get("target").and_then(Value::as_str).unwrap_or("");
        let text = item.get("text").and_then(Value::as_str).unwrap_or("");
        if (name, target, text) == main {
            continue;
        }
        // wait, done and ask_user are not follow-ups; a prose answer that
        // still carries one has it dropped here.
        if let Some(follow_up) = parse_follow_up(item)? {
            follow_ups.push(follow_up);
        }
    }
    Ok(follow_ups)
}

fn parse_follow_up(value: &Value) -> Result<Option<FollowUp>, ModelError> {
    // The forbidden actions are checked before anything else: they are
    // dropped, whatever else the item carries.
    let action_name = value.get("action").and_then(Value::as_str).unwrap_or("");
    if matches!(action_name, "wait" | "done" | "ask_user") {
        return Ok(None);
    }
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
    let (action, target, risky, why_risky) = match &step {
        Step::Act {
            action,
            target,
            risk,
            why_risky,
            ..
        } => (action.clone(), target.clone(), *risk, why_risky.clone()),
        // The action name check above already dropped done and ask_user; this
        // guards a prose answer with a mismatched name. A tool call is no
        // follow-up either: it is dropped the same way.
        Step::Done { .. } | Step::AskUser { .. } | Step::UseTool { .. } => return Ok(None),
    };
    if target.trim().is_empty() {
        return Err(ModelError::BadResponse(
            "follow-up target cannot be empty".into(),
        ));
    }
    Ok(Some(FollowUp {
        action,
        target,
        risky,
        why_risky,
        answer,
        expect,
    }))
}

fn parse_otherwise(value: &Value) -> Result<Vec<Alternative>, ModelError> {
    let Some(items) = value.get("otherwise").and_then(Value::as_array) else {
        // A strict server sends an empty array; null and missing mean none.
        return Ok(Vec::new());
    };
    if items.len() > MAX_ALTERNATIVES {
        return Err(ModelError::BadResponse(format!(
            "planner must return at most {MAX_ALTERNATIVES} alternatives"
        )));
    }
    let mut alternatives = Vec::new();
    for item in items {
        if let Some(alternative) = parse_alternative(item)? {
            alternatives.push(alternative);
        }
    }
    Ok(alternatives)
}

fn parse_alternative(value: &Value) -> Result<Option<Alternative>, ModelError> {
    let when = value
        .get("when")
        .and_then(Value::as_str)
        .filter(|when| !when.trim().is_empty())
        .ok_or_else(|| ModelError::BadResponse("alternative when cannot be empty".into()))?
        .to_owned();
    // An alternative only points at what is already on the screen: the
    // action must be a safe point action. Anything that types, waits or
    // ends the run is dropped before the direct parser ever sees it, so a
    // prose answer with a stray alternative cannot fail the whole plan.
    // The list is the schema's own, so the two cannot drift apart.
    let action_name = value.get("action").and_then(Value::as_str).unwrap_or("");
    if !super::schema::ALTERNATIVE_ACTIONS.contains(&action_name) {
        return Ok(None);
    }
    // An alternative never types text and is never risky. A prose answer
    // that carries either has it dropped instead of run.
    let marked_risky = value.get("risky").and_then(Value::as_bool).unwrap_or(false);
    let typed_text = value
        .get("text")
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty());
    if marked_risky || typed_text {
        return Ok(None);
    }
    let mut answer = value.clone();
    let Some(object) = answer.as_object_mut() else {
        return Err(ModelError::BadResponse(
            "alternative is not an object".into(),
        ));
    };
    object.remove("when");
    // As for follow-ups, placeholders keep the direct parser total; the run
    // rebuilds the action with the located point before it executes. The
    // direct parser requires text and risky, so an alternative item that
    // omits them gets an empty, non-risky placeholder.
    object.entry("seen".to_owned()).or_insert(json!(""));
    object.entry("progress".to_owned()).or_insert(json!(""));
    object.entry("x".to_owned()).or_insert(json!(0));
    object.entry("y".to_owned()).or_insert(json!(0));
    object.entry("text".to_owned()).or_insert(json!(""));
    object.entry("risky".to_owned()).or_insert(json!(false));
    let step = direct::parse_step_value(&answer)?;
    let (action, target) = match &step {
        Step::Act { action, target, .. } => (action.clone(), target.clone()),
        // The name check above already dropped done, ask_user and wait;
        // this guards a prose answer with a mismatched name.
        Step::Done { .. } | Step::AskUser { .. } | Step::UseTool { .. } => return Ok(None),
    };
    if !matches!(
        action,
        Action::Click { .. } | Action::Hover { .. } | Action::Scroll { .. }
    ) {
        return Ok(None);
    }
    if target.trim().is_empty() {
        return Err(ModelError::BadResponse(
            "alternative target cannot be empty".into(),
        ));
    }
    Ok(Some(Alternative {
        when,
        action,
        target,
        answer,
    }))
}
