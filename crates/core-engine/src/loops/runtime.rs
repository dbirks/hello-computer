//! Shared checked-action runtime for the fill and scroll state machines.

use std::{collections::BTreeMap, time::Instant};

use agent_types::{Action, DecisionRequest, DecisionResponse, NormPoint, Recorder, TraceEvent};

use crate::{
    direct,
    policy::{Step, StepContext},
};

use super::{
    LoopsPolicy, check, planner,
    state::{Direction, FillLoop, LoopKind, ScrollLoop},
};

pub(crate) async fn decide(
    policy: &LoopsPolicy,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
    request: DecisionRequest,
) -> Result<DecisionResponse, check::Stop> {
    let started = Instant::now();
    match policy.decider.decide(request).await {
        Ok(response) => {
            recorder.record(&TraceEvent::DeciderTick {
                tick: ctx.tick,
                answers: response.answers.clone(),
                latency_ms: direct::duration_millis(response.latency),
                usage: response.usage,
            });
            Ok(response)
        }
        Err(_) => {
            recorder.record(&TraceEvent::DeciderTick {
                tick: ctx.tick,
                answers: BTreeMap::new(),
                latency_ms: direct::duration_millis(started.elapsed()),
                usage: Default::default(),
            });
            Err(check::Stop {
                reason: "decider_error".into(),
                detail: "the decision model failed".into(),
            })
        }
    }
}

pub(crate) async fn hand_back(
    policy: &mut LoopsPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    reason: &str,
    detail: &str,
    prefix: Option<String>,
) -> Result<Step, agent_types::ModelError> {
    let summary = policy
        .active
        .as_ref()
        .map(|active| active.kind.summary(detail))
        .unwrap_or_else(|| detail.to_owned());
    policy.active = None;
    let note = combine(prefix, summary);
    policy.pending_history = Some(note.clone());
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: reason.into(),
    });
    if policy.planner_called {
        return Ok(wait_step(Some(note)));
    }
    Box::pin(planner::planner_call(policy, ctx, recorder)).await
}

pub(crate) fn finish_loop(
    policy: &mut LoopsPolicy,
    tick: u32,
    recorder: &dyn Recorder,
    prefix: Option<String>,
    detail: &str,
) {
    let summary = policy
        .active
        .as_ref()
        .map(|active| active.kind.summary(detail))
        .unwrap_or_else(|| detail.to_owned());
    policy.active = None;
    policy.pending_history = Some(combine(prefix, summary));
    recorder.record(&TraceEvent::Escalation {
        tick,
        reason: "loop_complete".into(),
    });
}

pub(crate) fn current_fill(
    policy: &mut LoopsPolicy,
) -> Result<&mut FillLoop, agent_types::ModelError> {
    let Some(active) = policy.active.as_mut() else {
        return Err(agent_types::ModelError::BadResponse(
            "loop state vanished".into(),
        ));
    };
    let LoopKind::FillForm(fill) = &mut active.kind else {
        return Err(agent_types::ModelError::BadResponse(
            "loop kind changed".into(),
        ));
    };
    Ok(fill)
}

pub(crate) fn current_scroll(
    policy: &mut LoopsPolicy,
) -> Result<&mut ScrollLoop, agent_types::ModelError> {
    let Some(active) = policy.active.as_mut() else {
        return Err(agent_types::ModelError::BadResponse(
            "loop state vanished".into(),
        ));
    };
    let LoopKind::ScrollTo(scroll) = &mut active.kind else {
        return Err(agent_types::ModelError::BadResponse(
            "loop kind changed".into(),
        ));
    };
    Ok(scroll)
}

pub(crate) fn mark_action(policy: &mut LoopsPolicy, internal_wait: bool) {
    if let Some(active) = policy.active.as_mut() {
        active.awaiting_action = true;
        active.internal_wait = internal_wait;
    }
}

pub(crate) fn wait_step(note: Option<String>) -> Step {
    Step::Act {
        action: Action::Wait { ms: 0 },
        target: "loop wait".into(),
        note,
        risk: false,
        why_risky: String::new(),
    }
}

pub(crate) fn scroll_step(
    direction: Direction,
    amount: i32,
    target: String,
    note: Option<String>,
) -> Step {
    Step::Act {
        action: Action::Scroll {
            at: NormPoint::new(0.5, 0.5),
            dx: 0,
            dy: match direction {
                Direction::Down => amount,
                Direction::Up => -amount,
            },
        },
        target,
        note,
        risk: false,
        why_risky: String::new(),
    }
}

pub(crate) fn combine(prefix: Option<String>, next: String) -> String {
    match prefix {
        Some(previous) if !previous.is_empty() => format!("{previous} {next}"),
        _ => next,
    }
}
