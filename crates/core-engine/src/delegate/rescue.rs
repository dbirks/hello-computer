//! Returning control to DirectPolicy, or asking for a fresh contract.

use agent_types::{ModelError, Recorder, TraceEvent};

use crate::policy::{Policy, Step, StepContext};

use super::{DelegatePolicy, planner_match};

pub(crate) enum RescueResult {
    Step(Step),
    NewContract,
}

/// A rescue is one ordinary DirectPolicy step. Up to three consecutive
/// rescues are allowed; a later rescue asks for a fresh contract instead.
pub(crate) async fn rescue(
    policy: &mut DelegatePolicy,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
    reason: String,
) -> Result<RescueResult, ModelError> {
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason,
    });
    if policy.consecutive_rescues >= policy.config.max_consecutive_rescues {
        policy.contract = None;
        policy.review = false;
        policy.last_contract_action = false;
        if policy.contracts_used >= policy.config.max_contracts {
            policy.direct_to_end = true;
            let step = policy.direct.next_step(ctx.clone(), recorder).await?;
            return Ok(RescueResult::Step(step));
        }
        return Ok(RescueResult::NewContract);
    }

    policy.consecutive_rescues += 1;
    let step = policy.direct.next_step(ctx.clone(), recorder).await?;
    if matches!(&step, Step::Act { .. }) {
        if let Some(contract) = policy.contract.as_mut() {
            contract.record_action();
            if let Some(choice) = planner_match::matching_option(contract, &step) {
                contract.mark_attempted(choice);
                contract.mark_done(choice);
            }
        }
    } else {
        // Done and AskUser are terminal for the engine. Do not continue a
        // delegation after either one.
        policy.direct_to_end = true;
    }
    policy.last_contract_action = false;
    Ok(RescueResult::Step(step))
}
