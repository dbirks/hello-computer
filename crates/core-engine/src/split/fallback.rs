//! Cap fallback: use a real decider action before returning an error.

use agent_types::{Effort, ModelError};

use crate::policy::Step;

use super::{SplitPolicy, decide::BestAnswer};

pub(crate) fn fallback(
    policy: &mut SplitPolicy,
    reason: String,
    error: Option<ModelError>,
    best: Option<BestAnswer>,
    effort: Effort,
) -> Result<Step, ModelError> {
    if let Some(best) = best {
        if let Some(plan) = policy.plan.as_mut() {
            plan.ticks = plan.ticks.saturating_add(1);
            plan.effort = effort;
        }
        return Ok(best.step);
    }
    match error {
        Some(error) => Err(error),
        None => Err(ModelError::BadResponse(format!(
            "planner call cap reached: {reason}"
        ))),
    }
}
