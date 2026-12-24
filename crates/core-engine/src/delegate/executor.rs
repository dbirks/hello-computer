//! The delegation state machine around one planner contract.

use agent_types::{ModelError, Recorder, TraceEvent};

use crate::{
    direct,
    policy::{Policy, Step, StepContext, last_action_changed},
};

use super::{
    DelegatePolicy, decide, interpret, planner,
    rescue::{self, RescueResult},
};

pub(crate) async fn next_step(
    policy: &mut DelegatePolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, ModelError> {
    handle_correction(policy, &ctx, recorder).await;
    let mut done_reasks = 0;
    loop {
        if policy.direct_to_end || policy.review {
            policy.last_contract_action = false;
            return policy.direct.next_step(ctx, recorder).await;
        }
        if policy.contract.is_none() {
            if policy.contracts_used >= policy.config.max_contracts {
                policy.direct_to_end = true;
                continue;
            }
            planner::request_contract(policy, &ctx, recorder).await?;
            continue;
        }
        if policy
            .contract
            .as_ref()
            .and_then(|contract| contract.current_subgoal())
            .is_none()
        {
            policy.review = true;
            continue;
        }

        if policy.last_contract_action && ctx.last.is_none_or(|last| !last_action_changed(last)) {
            if let Some(step) =
                rescue_and_continue(policy, &ctx, recorder, "action_changed_nothing".into()).await?
            {
                return Ok(step);
            }
            done_reasks = 0;
            continue;
        }
        let actions_taken = policy
            .contract
            .as_ref()
            .map_or(0, |contract| contract.actions_taken());
        if actions_taken >= policy.config.max_actions {
            if let Some(step) =
                rescue_and_continue(policy, &ctx, recorder, "subgoal_action_limit".into()).await?
            {
                return Ok(step);
            }
            done_reasks = 0;
            continue;
        }

        let contract = policy
            .contract
            .as_ref()
            .ok_or_else(|| ModelError::BadResponse("delegation contract vanished".into()))?;
        let check = decide::request(&ctx, contract)?;
        let response = match policy.decider.decide(check.request.clone()).await {
            Ok(response) => response,
            Err(_) => {
                if let Some(step) =
                    rescue_and_continue(policy, &ctx, recorder, "decider_error".into()).await?
                {
                    return Ok(step);
                }
                done_reasks = 0;
                continue;
            }
        };
        recorder.record(&TraceEvent::DeciderTick {
            tick: ctx.tick,
            answers: response.answers.clone(),
            latency_ms: direct::duration_millis(response.latency),
            usage: response.usage,
        });
        let decision = match interpret::interpret(&response, &check, contract, &policy.config) {
            Ok(decision) => decision,
            Err(_) => {
                if let Some(step) =
                    rescue_and_continue(policy, &ctx, recorder, "decider_error".into()).await?
                {
                    return Ok(step);
                }
                done_reasks = 0;
                continue;
            }
        };

        match decision {
            interpret::Decision::Done => {
                recorder.record(&TraceEvent::Escalation {
                    tick: ctx.tick,
                    reason: "subgoal_finished".into(),
                });
                let contract = policy.contract.as_mut().ok_or_else(|| {
                    ModelError::BadResponse("delegation contract vanished".into())
                })?;
                contract.advance();
                policy.consecutive_rescues = 0;
                policy.last_contract_action = false;
                done_reasks += 1;
                if contract.current_subgoal().is_none() {
                    policy.review = true;
                    continue;
                }
                if done_reasks >= policy.config.max_done_reasks {
                    if let Some(step) =
                        rescue_and_continue(policy, &ctx, recorder, "done_recheck_limit".into())
                            .await?
                    {
                        return Ok(step);
                    }
                    done_reasks = 0;
                    continue;
                }
            }
            interpret::Decision::Rescue { reason, choice } => {
                let reason = if let Some(choice) = choice {
                    let contract = policy.contract.as_mut().ok_or_else(|| {
                        ModelError::BadResponse("delegation contract vanished".into())
                    })?;
                    if contract.is_attempted(choice) {
                        "repeat_option".to_owned()
                    } else {
                        contract.mark_attempted(choice);
                        reason
                    }
                } else {
                    reason
                };
                if let Some(step) = rescue_and_continue(policy, &ctx, recorder, reason).await? {
                    return Ok(step);
                }
                done_reasks = 0;
                continue;
            }
            interpret::Decision::Act { choice, point } => {
                let contract = policy.contract.as_mut().ok_or_else(|| {
                    ModelError::BadResponse("delegation contract vanished".into())
                })?;
                if contract.is_attempted(choice) {
                    if let Some(step) =
                        rescue_and_continue(policy, &ctx, recorder, "repeat_option".into()).await?
                    {
                        return Ok(step);
                    }
                    done_reasks = 0;
                    continue;
                }
                contract.mark_attempted(choice);
                let step = contract.step(choice, point)?;
                contract.mark_done(choice);
                contract.record_action();
                policy.consecutive_rescues = 0;
                policy.last_contract_action = true;
                return Ok(step);
            }
        }
    }
}

async fn handle_correction(
    policy: &mut DelegatePolicy,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
) {
    if !policy.direct.correction_arrived(ctx.ledger) {
        return;
    }
    policy.direct.restate_correction(ctx, recorder).await;
    policy.direct.decided(ctx.ledger);
    policy.contract = None;
    policy.review = false;
    policy.consecutive_rescues = 0;
    policy.last_contract_action = false;
    policy.direct_to_end = policy.contracts_used >= policy.config.max_contracts;
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: "user_correction".into(),
    });
}

async fn rescue_and_continue(
    policy: &mut DelegatePolicy,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
    reason: String,
) -> Result<Option<Step>, ModelError> {
    match rescue::rescue(policy, ctx, recorder, reason).await? {
        RescueResult::Step(step) => Ok(Some(step)),
        RescueResult::NewContract => {
            if policy.contracts_used >= policy.config.max_contracts {
                policy.direct_to_end = true;
            } else {
                planner::request_contract(policy, ctx, recorder).await?;
            }
            Ok(None)
        }
    }
}
