//! Planner calls and the hand-off back from a loop.

use crate::{
    direct,
    policy::{Step, StepContext},
};
use agent_types::{ChatPart, ChatRequest, ModelError, Recorder, TraceEvent};

use super::{LOOPS_SYSTEM_PROMPT, LoopsPolicy, executor::run_active, runtime::wait_step, schema};

pub(crate) async fn planner_call(
    policy: &mut LoopsPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    planner_call_inner(policy, ctx, recorder).await
}

async fn planner_call_inner(
    policy: &mut LoopsPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    // The goal restatement below can also call the planner. Once any planner
    // request has happened in this engine step, a loop hand-back yields a
    // no-op tick rather than making another planner call in that step.
    policy.planner_called = true;
    policy.direct.restate_correction(&ctx, recorder).await;
    let (mut request, mut prompt) = direct::planner_request(&ctx, policy.direct.goal_now());
    request.schema = Some(("next_action".into(), schema::planner_schema(&policy.config)));
    replace_prompt(&mut request, &mut prompt);
    if let Some(history) = policy.pending_history.as_deref() {
        add_history_to_request(&mut request, &mut prompt, &ctx, history);
    }
    recorder.record(&TraceEvent::PlannerRequest {
        tick: ctx.tick,
        effort: direct::effort_name(ctx.effort).into(),
        prompt,
    });

    let response = policy.planner.complete(request).await?;
    recorder.record(&TraceEvent::PlannerResponse {
        tick: ctx.tick,
        text: response.text.clone(),
        latency_ms: direct::duration_millis(response.latency),
        usage: response.usage,
        action_ready_ms: None,
    });
    policy.direct.decided(ctx.ledger);
    let value = match &response.json {
        Some(value) => value.clone(),
        None => direct::response_json(&response.text)?,
    };

    if schema::is_loop(&value) {
        let planned = schema::parse_loop(&value, &policy.config)?;
        if planned.planned_risky || planned.deterministic_risky() {
            add_history(policy, "Risky loop handed back to the planner.".into());
            policy.active = None;
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: "risky_loop".into(),
            });
            let note = policy
                .pending_history
                .clone()
                .unwrap_or_else(|| "Risky loop handed back to the planner.".into());
            return Ok(wait_step(Some(note)));
        }
        policy.active = Some(planned);
        return Box::pin(run_active(policy, ctx, recorder)).await;
    }

    let step = direct::parse_step_value(&schema::without_loop_fields(&value))?;
    Ok(finish_planner_step(policy, step, recorder))
}

fn add_history_to_request(
    request: &mut ChatRequest,
    prompt: &mut String,
    ctx: &StepContext<'_>,
    history: &str,
) {
    if let Some(ChatPart::Text(text)) = request
        .turns
        .get_mut(1)
        .and_then(|turn| turn.parts.first_mut())
    {
        text.push_str("\n\nLoop history:\n");
        text.push_str(history);
    }
    let tail = direct::volatile_tail(ctx.window, ctx.last, ctx.tick, ctx.turn_limit);
    let marker = format!("\n\n{tail}");
    if let Some(index) = prompt.rfind(&marker) {
        prompt.insert_str(index, &format!("\n\nLoop history:\n{history}"));
    }
}

fn replace_prompt(request: &mut ChatRequest, prompt: &mut String) {
    if let Some(turn) = request.turns.first_mut() {
        for part in &mut turn.parts {
            if let ChatPart::Text(text) = part
                && text == direct::SYSTEM_PROMPT
            {
                *text = LOOPS_SYSTEM_PROMPT.into();
            }
        }
    }
    *prompt = prompt.replacen(direct::SYSTEM_PROMPT, LOOPS_SYSTEM_PROMPT, 1);
}

fn finish_planner_step(policy: &mut LoopsPolicy, mut step: Step, recorder: &dyn Recorder) -> Step {
    let Some(history) = policy.pending_history.take() else {
        return step;
    };
    if let Step::Act { note, .. } = &mut step {
        *note = Some(match note.take() {
            Some(existing) if !existing.is_empty() => format!("{history} {existing}"),
            _ => history,
        });
    } else {
        // Done and AskUser have no action note on which to put the history.
        recorder.record(&TraceEvent::Notice { text: history });
    }
    step
}

pub(crate) fn add_history(policy: &mut LoopsPolicy, history: String) {
    policy.pending_history = Some(match policy.pending_history.take() {
        Some(previous) if !previous.is_empty() => format!("{previous} {history}"),
        _ => history,
    });
}
