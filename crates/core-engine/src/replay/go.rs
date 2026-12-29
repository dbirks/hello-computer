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

/// A found click close enough to the saved click to trust without a model.
pub(crate) const SAME_PLACE_PIXELS: u32 = 14;

/// What the saved picture found on the live screen.
#[derive(Clone, Copy)]
pub(crate) enum PictureHit {
    Here(NormPoint),
    Elsewhere(NormPoint),
    No,
}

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
/// fits at exactly one place near the saved click, the step runs there
/// without asking anything. A match far from the saved click needs the
/// model's agreement. Several places or none go on as without a picture.
/// Risky steps never get here.
pub(crate) fn found_by_picture(
    step: &RecipeStep,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
) -> PictureHit {
    let Some(patch) = step.picture.as_ref() else {
        return PictureHit::No;
    };
    let found = picture::find(patch, &ctx.frame.image);
    let (reason, hit) = match found {
        Found::One(point) => {
            let same_place = match patch.place {
                None => true,
                Some((saved_x, saved_y)) => {
                    let (x, y) = point.to_pixels(ctx.frame.size());
                    x.abs_diff(saved_x) <= SAME_PLACE_PIXELS
                        && y.abs_diff(saved_y) <= SAME_PLACE_PIXELS
                }
            };
            if same_place {
                ("found_by_picture", PictureHit::Here(point))
            } else {
                ("picture_elsewhere", PictureHit::Elsewhere(point))
            }
        }
        Found::Several => ("picture_several", PictureHit::No),
        Found::Nowhere => ("picture_nowhere", PictureHit::No),
    };
    recorder.record(&TraceEvent::Escalation {
        tick: ctx.tick,
        reason: reason.into(),
    });
    hit
}
