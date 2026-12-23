//! The planner request: built exactly like DirectPolicy's, plus `then`.

use std::sync::Arc;

use agent_types::{
    ChatModel, ChatPart, ChatRequest, ChatRole, ChatTurn, ModelError, Recorder, TraceEvent,
};

use crate::direct;

use super::{
    plan::{PlannerOutcome, SYSTEM_PROMPT, parse_response},
    schema::planner_schema,
};

/// One planner call: the DirectPolicy prompt zones, the same layout, and the
/// same answer shape extended with the `then` list. Callers must make at
/// most one of these per step, so the split policy can never be slower in
/// planner calls than the single-model policy.
pub(crate) async fn request(
    planner: &Arc<dyn ChatModel>,
    ctx: &crate::policy::StepContext<'_>,
    goal_now: Option<&str>,
    recorder: &dyn Recorder,
) -> Result<PlannerOutcome, ModelError> {
    let text_a = direct::goal_and_ledger(ctx.goal, ctx.ledger, goal_now);
    let text_b = direct::volatile_tail(ctx.window, ctx.last, ctx.tick, ctx.turn_limit);
    let prompt = format!("{SYSTEM_PROMPT}\n\n{text_a}\n\n{text_b}");
    recorder.record(&TraceEvent::PlannerRequest {
        tick: ctx.tick,
        effort: direct::effort_name(ctx.effort).into(),
        prompt,
    });

    let request = ChatRequest {
        turns: vec![
            ChatTurn::text(ChatRole::System, SYSTEM_PROMPT),
            ChatTurn {
                role: ChatRole::User,
                parts: vec![
                    ChatPart::Text(text_a),
                    ChatPart::Text(text_b),
                    ChatPart::Image(Arc::clone(&ctx.frame.image)),
                ],
            },
        ],
        schema: Some(("next_action".into(), planner_schema())),
        effort: ctx.effort,
        max_tokens: 3000,
    };
    let response = planner.complete(request).await?;
    recorder.record(&TraceEvent::PlannerResponse {
        tick: ctx.tick,
        text: response.text.clone(),
        latency_ms: direct::duration_millis(response.latency),
        usage: response.usage,
    });
    parse_response(&response)
}
