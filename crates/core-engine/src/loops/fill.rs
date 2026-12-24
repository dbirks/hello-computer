//! One checked field per engine step.

use agent_types::{Action, Recorder};

use crate::policy::{Step, StepContext};

use super::{
    LoopsPolicy, check,
    runtime::{
        combine, current_fill, decide, finish_loop, hand_back, mark_action, scroll_step, wait_step,
    },
    state::{Direction, FillLoop, field_risky},
};

pub(crate) async fn run(
    policy: &mut LoopsPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    fill: FillLoop,
    prefix: Option<String>,
) -> Result<Step, agent_types::ModelError> {
    let Some(field) = fill.fields.get(fill.index).cloned() else {
        finish_loop(policy, ctx.tick, recorder, prefix, "all fields are done");
        return Box::pin(super::planner::planner_call(policy, ctx, recorder)).await;
    };
    if field_risky(&field) {
        return hand_back(
            policy,
            ctx,
            recorder,
            "risky_loop",
            &format!("risky field {}", field.field),
            prefix,
        )
        .await;
    }
    let response = match decide(
        policy,
        &ctx,
        recorder,
        check::fill_request(&ctx, &field, fill.previous.as_ref()),
    )
    .await
    {
        Ok(response) => response,
        Err(stop) => {
            return hand_back(policy, ctx, recorder, &stop.reason, &stop.detail, prefix).await;
        }
    };
    match check::interpret_fill(&response, &policy.config, &field, fill.previous.as_ref()) {
        check::FillDecision::Stop(stop) => {
            hand_back(policy, ctx, recorder, &stop.reason, &stop.detail, prefix).await
        }
        check::FillDecision::AlreadyCorrect => {
            let (done, total) = {
                let current = current_fill(policy)?;
                current.index += 1;
                current.skipped += 1;
                current.scrolls = 0;
                (current.index, current.fields.len())
            };
            if done == total {
                finish_loop(
                    policy,
                    ctx.tick,
                    recorder,
                    prefix,
                    "all fields are filled or already correct",
                );
                Box::pin(super::planner::planner_call(policy, ctx, recorder)).await
            } else {
                let note = format!(
                    "Fill loop skipped \"{}\"; already correct. {done} of {total} fields done.",
                    field.field
                );
                let step = wait_step(Some(combine(prefix, note)));
                mark_action(policy, true);
                Ok(step)
            }
        }
        check::FillDecision::Fill(point) => {
            let note = format!("Fill loop filling \"{}\".", field.field);
            let step = Step::Act {
                action: Action::Fill {
                    at: point,
                    text: field.text.clone(),
                    replace: true,
                    submit: false,
                },
                target: field.field.clone(),
                note: Some(combine(prefix, note)),
                risk: false,
                why_risky: String::new(),
            };
            if let Some(active) = policy.active.as_mut() {
                active.pending_fill = true;
            }
            mark_action(policy, false);
            Ok(step)
        }
        check::FillDecision::Scroll => {
            if fill.scrolls >= policy.config.max_field_scrolls {
                return hand_back(
                    policy,
                    ctx,
                    recorder,
                    "not_found",
                    &format!("could not find {}", field.decision_name()),
                    prefix,
                )
                .await;
            }
            let scrolls = {
                let current = current_fill(policy)?;
                current.scrolls += 1;
                // It was checked on this screenshot, and may scroll out of view.
                current.previous = None;
                current.scrolls
            };
            let note = format!(
                "Fill loop could not see \"{}\"; scrolled down {} ({scrolls} of {}).",
                field.field, policy.config.field_scroll_notches, policy.config.max_field_scrolls
            );
            let step = scroll_step(
                Direction::Down,
                policy.config.field_scroll_notches,
                field.field,
                Some(combine(prefix, note)),
            );
            mark_action(policy, false);
            Ok(step)
        }
    }
}
