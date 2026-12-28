//! One recipe step carried out, and the saved picture that finds its place
//! without asking a model.

use agent_types::{ModelError, NormPoint, Recorder, TraceEvent};

use crate::policy::{Step, StepContext};

use super::super::{
    picture::{self, Found},
    policy::ReplayPolicy,
    recipe::RecipeStep,
};
use super::{advance, end_recipe, mark_recipe_step};

/// The recipe does its step, and a pause it was in is over.
pub(crate) async fn go(
    policy: &mut ReplayPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    current: &RecipeStep,
    point: Option<NormPoint>,
) -> Result<Step, ModelError> {
    let Ok(step) = current.step(point) else {
        return end_recipe(policy, ctx, recorder, "invalid_recipe_step").await;
    };
    if let Some(state) = policy.state.as_mut() {
        state.pause = None;
    }
    advance(policy, 1);
    mark_recipe_step(policy, &ctx);
    Ok(step)
}

/// The saved picture of the step goes before the small model: when the patch
/// fits at exactly one place on the screen, the step runs at the found click
/// without asking anything. Several places or none go on as without a
/// picture. All three go into the trace. Risky steps never get here.
pub(crate) fn found_by_picture(
    step: &RecipeStep,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
) -> Option<NormPoint> {
    let found = picture::find(step.picture.as_ref()?, &ctx.frame.image);
    let (reason, point) = match found {
        Found::One(point) => ("found_by_picture", Some(point)),
        Found::Several => ("picture_several", None),
        Found::Nowhere => ("picture_nowhere", None),
    };
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: reason.into(),
    });
    point
}
