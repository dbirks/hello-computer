//! Planner calls, fallback requests and loop hand-offs.

use crate::{
    direct,
    policy::{Step, StepContext},
};
use agent_types::{ChatPart, ChatRequest, ModelError, Recorder, TraceEvent};

use super::{
    LOOPS_SYSTEM_PROMPT, LoopsPolicy,
    executor::run_active,
    runtime::{hand_back, wait_step},
    schema,
};

pub(crate) async fn planner_call(
    policy: &mut LoopsPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    planner_call_inner(policy, ctx, recorder, false).await
}

/// Ask for a normal action after a loop failed to start in this step.
pub(crate) async fn planner_call_fallback(
    policy: &mut LoopsPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    planner_call_inner(policy, ctx, recorder, true).await
}

async fn planner_call_inner(
    policy: &mut LoopsPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    force_normal: bool,
) -> Result<Step, ModelError> {
    if policy.planner_calls >= policy.config.max_planner_calls {
        return Ok(wait_step(policy.pending_history.clone()));
    }
    policy.direct.restate_correction(&ctx, recorder).await;
    let offer = schema::LoopOffer {
        fill_form: !force_normal && !policy.is_suppressed("fill_form", ctx.tick),
        scroll_to: !force_normal && !policy.is_suppressed("scroll_to", ctx.tick),
    };
    let (mut request, mut prompt) =
        // The loops policy runs no aim check, so the request carries the
        // schema without the aim description; it replaces the schema right
        // after with its own loop schema anyway.
        direct::planner_request(&ctx, policy.direct.goal_now(), direct::SYSTEM_PROMPT, false);
    request.schema = Some((
        "next_action".into(),
        schema::planner_schema(&policy.config, offer),
    ));
    replace_prompt(
        &mut request,
        &mut prompt,
        &loop_prompt(policy, ctx.tick, force_normal),
    );
    if let Some(history) = policy.pending_history.as_deref() {
        add_zone(
            &mut request,
            &mut prompt,
            &ctx,
            Some("Loop history"),
            history,
        );
    }
    if let Some(note) = policy.planner_note.as_deref() {
        add_zone(&mut request, &mut prompt, &ctx, None, note);
    }
    recorder.record(&TraceEvent::PlannerRequest {
        tick: ctx.tick,
        effort: direct::effort_name(ctx.effort).into(),
        prompt,
    });

    policy.planner_calls = policy.planner_calls.saturating_add(1);
    let response = policy.planner.complete(request).await?;
    policy.planner_note = None;
    recorder.record(&TraceEvent::PlannerResponse {
        tick: ctx.tick,
        text: response.text.clone(),
        latency_ms: direct::duration_millis(response.latency),
        usage: response.usage,
        action_ready_ms: None,
        waited_ms: None,
    });
    policy.direct.decided(ctx.ledger);
    let value = match &response.json {
        Some(value) => value.clone(),
        None => direct::response_json(&response.text)?,
    };

    if schema::is_loop(&value) {
        let action = value
            .get("action")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("loop");
        let offered = match action {
            "fill_form" => offer.fill_form,
            "scroll_to" => offer.scroll_to,
            _ => false,
        };
        if force_normal || !offered {
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: "loop_not_offered".into(),
            });
            return Ok(wait_step(Some(
                "Planner must choose a normal action.".into(),
            )));
        }
        let planned = schema::parse_loop(&value, &policy.config)?;
        policy.active = Some(planned);
        if policy
            .active
            .as_ref()
            .is_some_and(|active| active.planned_risky || active.deterministic_risky())
        {
            let prefix = policy.pending_history.take();
            return hand_back(
                policy,
                ctx,
                recorder,
                "risky_loop",
                "the planner marked the loop risky",
                prefix,
            )
            .await;
        }
        return Box::pin(run_active(policy, ctx, recorder)).await;
    }

    let step = direct::parse_step_value(&schema::without_loop_fields(&value))?;
    Ok(finish_planner_step(policy, step, recorder))
}

fn loop_prompt(policy: &LoopsPolicy, tick: u32, force_normal: bool) -> String {
    if force_normal {
        return direct::SYSTEM_PROMPT.into();
    }
    let fill_suppressed = policy.is_suppressed("fill_form", tick);
    let scroll_suppressed = policy.is_suppressed("scroll_to", tick);
    LOOPS_SYSTEM_PROMPT
        .lines()
        .filter(|line| {
            !(fill_suppressed && line.contains("fill_form"))
                && !(scroll_suppressed && line.contains("scroll_to"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn add_zone(
    request: &mut ChatRequest,
    prompt: &mut String,
    ctx: &StepContext<'_>,
    label: Option<&str>,
    text: &str,
) {
    let addition = match label {
        Some(label) => format!("\n\n{label}\n{text}"),
        None => format!("\n\n{text}"),
    };
    if let Some(ChatPart::Text(part)) = request
        .turns
        .get_mut(1)
        .and_then(|turn| turn.parts.first_mut())
    {
        part.push_str(&addition);
    }
    let tail = direct::volatile_tail(ctx.window, ctx.last, ctx.tick, ctx.turn_limit);
    let marker = format!("\n\n{tail}");
    if let Some(index) = prompt.rfind(&marker) {
        prompt.insert_str(index, &addition);
    }
}

fn replace_prompt(request: &mut ChatRequest, prompt: &mut String, replacement: &str) {
    if let Some(turn) = request.turns.first_mut() {
        for part in &mut turn.parts {
            if let ChatPart::Text(text) = part
                && text == direct::SYSTEM_PROMPT
            {
                *text = replacement.into();
            }
        }
    }
    *prompt = prompt.replacen(direct::SYSTEM_PROMPT, replacement, 1);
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
