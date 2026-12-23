//! Planner requests use the same three cache zones as DirectPolicy.

use std::{sync::Arc, time::Duration};

use agent_types::{
    ChatModel, ChatPart, ChatRequest, ChatRole, ChatTurn, Effort, ModelError, Recorder, TraceEvent,
};

use crate::{
    direct::screen_changed,
    policy::{StepContext, action_label},
};

use super::{
    plan::{PlannerOutcome, SYSTEM_PROMPT, Waypoint, parse_response},
    schema::planner_schema,
};

pub(crate) async fn request(
    planner: &Arc<dyn ChatModel>,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
    reason: Option<&str>,
    final_check: bool,
    active: Option<(&Waypoint, usize)>,
) -> Result<PlannerOutcome, ModelError> {
    let text_a = goal_and_ledger(ctx);
    let text_b = volatile_tail(ctx, reason, final_check, active);
    let prompt = format!("{SYSTEM_PROMPT}\n\n{text_a}\n\n{text_b}");
    recorder.record(&TraceEvent::PlannerRequest {
        tick: ctx.tick,
        effort: effort_name(ctx.effort).into(),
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
        schema: Some(("waypoint_plan".into(), planner_schema())),
        effort: ctx.effort,
        max_tokens: 3000,
    };
    let response = planner.complete(request).await?;
    recorder.record(&TraceEvent::PlannerResponse {
        tick: ctx.tick,
        text: response.text.clone(),
        latency_ms: duration_millis(response.latency),
        usage: response.usage,
    });
    parse_response(&response)
}

fn goal_and_ledger(ctx: &StepContext<'_>) -> String {
    let contents = if ctx.ledger.lines().is_empty() {
        "Nothing yet.".to_owned()
    } else {
        // The placeholder remains a prefix when the first facts are appended.
        format!("Nothing yet.\n{}", ctx.ledger.render())
    };
    format!("Goal: {}\n\nSo far:\n{contents}", ctx.goal)
}

fn volatile_tail(
    ctx: &StepContext<'_>,
    reason: Option<&str>,
    final_check: bool,
    active: Option<(&Waypoint, usize)>,
) -> String {
    let window = ctx
        .window
        .map(|window| format!("Window: {}", window.title))
        .unwrap_or_else(|| "Window: unknown".into());
    let last = ctx
        .last
        .map(|last| {
            let changed = if screen_changed(last) { "yes" } else { "no" };
            format!(
                "Last action: {} on \"{}\". Screen changed: {changed} ({:.3}).",
                action_label(&last.action),
                last.target,
                last.changed
            )
        })
        .unwrap_or_else(|| "Last action: none. Screen changed: not applicable.".into());
    let mut tail = format!("{window}\n{last}");
    if final_check {
        tail.push_str("\nConfirm the goal using this fresh screenshot. Return done only if it is visibly met; otherwise return a revised plan or ask_user.");
    } else if let Some((waypoint, index)) = active {
        tail.push_str(&format!(
            "\nActive waypoint index {}: {}. Target: {}. Expected: {}",
            index + 1,
            waypoint.intent,
            waypoint.target_hint,
            waypoint.expected_outcome
        ));
    }
    if let Some(reason) = reason {
        tail.push_str(&format!("\nEscalation reason: {reason}"));
    }
    tail
}

fn effort_name(effort: Effort) -> &'static str {
    match effort {
        Effort::None => "none",
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
    }
}

fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
