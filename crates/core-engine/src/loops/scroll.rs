//! Scroll until a target is visible, then click or hand back.

use agent_types::{Action, MouseButton, Recorder};

use crate::policy::{Step, StepContext};

use super::{
    LoopsPolicy, check,
    runtime::{combine, current_scroll, decide, hand_back, mark_action, scroll_step},
    state::{Direction, ScrollLoop},
};

pub(crate) async fn run(
    policy: &mut LoopsPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
    scroll: ScrollLoop,
    prefix: Option<String>,
) -> Result<Step, agent_types::ModelError> {
    let response = match decide(policy, &ctx, recorder, check::scroll_request(&ctx, &scroll)).await
    {
        Ok(response) => response,
        Err(stop) => {
            return hand_back(policy, ctx, recorder, &stop.reason, &stop.detail, prefix).await;
        }
    };
    match check::interpret_scroll(&response, &policy.config, &scroll.target) {
        check::ScrollDecision::Stop(stop) => {
            hand_back(policy, ctx, recorder, &stop.reason, &stop.detail, prefix).await
        }
        check::ScrollDecision::Scroll => {
            if scroll.scrolls >= policy.config.max_target_scrolls {
                return hand_back(
                    policy,
                    ctx,
                    recorder,
                    "not_found",
                    &format!("could not find {}", scroll.target),
                    prefix,
                )
                .await;
            }
            let scrolls = {
                let current = current_scroll(policy)?;
                current.scrolls += 1;
                current.scrolls
            };
            let note = format!(
                "Scroll loop could not see \"{}\"; scrolled {} {} ({scrolls} of {}).",
                scroll.target,
                match scroll.direction {
                    Direction::Down => "down",
                    Direction::Up => "up",
                },
                policy.config.target_scroll_notches,
                policy.config.max_target_scrolls
            );
            let step = scroll_step(
                scroll.direction,
                policy.config.target_scroll_notches,
                scroll.target,
                Some(combine(prefix, note)),
            );
            mark_action(policy, false);
            Ok(step)
        }
        check::ScrollDecision::Click(point) => {
            if !scroll.then_click {
                return hand_back(
                    policy,
                    ctx,
                    recorder,
                    "target_visible",
                    "the target is visible; the planner must choose the next action",
                    prefix,
                )
                .await;
            }
            let note = format!("Scroll loop found \"{}\" and clicked it.", scroll.target);
            let step = Step::Act {
                action: Action::Click {
                    at: point,
                    button: MouseButton::Left,
                    count: 1,
                },
                target: scroll.target.clone(),
                note: Some(combine(prefix, note)),
                risk: false,
                why_risky: String::new(),
            };
            if let Some(active) = policy.active.as_mut() {
                active.pending_click = true;
            }
            mark_action(policy, false);
            Ok(step)
        }
    }
}
