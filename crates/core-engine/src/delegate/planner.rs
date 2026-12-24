//! The one planner call that creates or replaces a delegation contract.

use agent_types::{ChatPart, ChatRequest, ChatRole, ChatTurn, Recorder, TraceEvent};

use crate::direct;

use super::{DelegatePolicy, SYSTEM_PROMPT, contract, schema, state::ContractState};

pub(crate) async fn request_contract(
    policy: &mut DelegatePolicy,
    ctx: &crate::policy::StepContext<'_>,
    recorder: &dyn Recorder,
) {
    if policy.contracts_used >= policy.config.max_contracts {
        policy.direct_to_end = true;
        return;
    }
    policy.contracts_used += 1;
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: "new_contract".into(),
    });
    let text_a = direct::goal_and_ledger(ctx.goal, ctx.ledger, policy.direct.goal_now());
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
                    ChatPart::Image(std::sync::Arc::clone(&ctx.frame.image)),
                ],
            },
        ],
        schema: Some(("contract".into(), schema::schema(&policy.config))),
        effort: ctx.effort,
        max_tokens: 3000,
    };
    let response = match policy.planner.complete(request).await {
        Ok(response) => response,
        Err(_) => {
            contract_failed(policy, recorder, ctx.tick);
            return;
        }
    };
    recorder.record(&TraceEvent::PlannerResponse {
        tick: ctx.tick,
        text: response.text.clone(),
        latency_ms: direct::duration_millis(response.latency),
        usage: response.usage,
        action_ready_ms: None,
        waited_ms: None,
    });
    let contract = match contract::parse_response(&response, &policy.config, recorder, ctx.tick) {
        Ok(contract) => contract,
        Err(_) => {
            contract_failed(policy, recorder, ctx.tick);
            return;
        }
    };
    policy.contract = Some(ContractState::new(contract, policy.config.max_scroll_uses));
    policy.review = false;
    policy.direct_to_end = false;
    policy.consecutive_rescues = 0;
    policy.last_contract_action = false;
    policy.direct.decided(ctx.ledger);
}

fn contract_failed(policy: &mut DelegatePolicy, recorder: &dyn Recorder, tick: u32) {
    policy.contract = None;
    policy.review = false;
    policy.direct_to_end = true;
    policy.consecutive_rescues = 0;
    policy.last_contract_action = false;
    recorder.record(&TraceEvent::Escalation {
        tick,
        reason: "contract_error".into(),
    });
}
