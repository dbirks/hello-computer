//! Engine-step correction and unchanged-action gates.

use agent_types::{Action, Recorder, TraceEvent};

use crate::policy::{Step, StepContext};

use super::{
    LoopsPolicy, fill, planner,
    runtime::{finish_loop, hand_back},
    scroll,
    state::LoopKind,
};

pub(crate) async fn next_step(
    policy: &mut LoopsPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, agent_types::ModelError> {
    policy.planner_calls = 0;
    if policy.direct.correction_arrived(ctx.ledger) {
        if let Some(active) = policy.active.take() {
            let action = active.kind.action_name();
            policy.suppress(action, ctx.tick);
            policy.planner_note = Some(format!(
                "{action} stopped: user correction; take a normal action"
            ));
            planner::add_history(policy, "Loop stopped after user correction.".into());
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: "user_correction".into(),
            });
        }
        return planner::planner_call(policy, ctx, recorder).await;
    }

    let mut finished_fill = false;
    let mut finished_click = false;
    if let Some(active) = policy.active.as_mut()
        && active.awaiting_action
    {
        if active.internal_wait {
            active.internal_wait = false;
            active.awaiting_action = false;
        } else {
            // A single typed character can change less than the engine's
            // general 0.001 progress threshold. For a loop, only an exactly
            // unchanged screen means the action did nothing; the next
            // decider check verifies the result. An interrupted fill leaves
            // the previous LastAction in place, so also require the matching
            // action before counting the loop step as complete.
            let stale_fill = active.pending_fill
                && match (&active.kind, ctx.last) {
                    (LoopKind::FillForm(fill), Some(last)) => {
                        let current = fill.fields.get(fill.index);
                        !matches!(&last.action, Action::Fill { .. })
                            || current.is_none_or(|field| last.target != field.field)
                    }
                    _ => true,
                };
            let stale_click = active.pending_click
                && match (&active.kind, ctx.last) {
                    (LoopKind::ScrollTo(scroll), Some(last)) => {
                        !matches!(&last.action, Action::Click { .. })
                            || last.target != scroll.target
                    }
                    _ => true,
                };
            let unchanged = match ctx.last {
                Some(last) => last.changed <= 0.0,
                None => true,
            } || stale_fill
                || stale_click;
            if unchanged {
                let prefix = policy.pending_history.take();
                return hand_back(
                    policy,
                    ctx,
                    recorder,
                    "action_changed_nothing",
                    "the last loop action changed nothing",
                    prefix,
                )
                .await;
            }
            active.awaiting_action = false;
            if active.pending_fill {
                let LoopKind::FillForm(fill) = &mut active.kind else {
                    return Err(agent_types::ModelError::BadResponse(
                        "loop kind changed".into(),
                    ));
                };
                fill.previous = fill.fields.get(fill.index).cloned();
                fill.filled += 1;
                fill.index += 1;
                fill.scrolls = 0;
                active.pending_fill = false;
                finished_fill = fill.index == fill.fields.len();
            }
            if active.pending_click {
                active.pending_click = false;
                finished_click = true;
            }
        }
    }

    if finished_fill || finished_click {
        let prefix = policy.pending_history.take();
        let detail = if finished_fill {
            "all fields are done"
        } else {
            "target found and clicked"
        };
        finish_loop(policy, ctx.tick, recorder, prefix, detail);
        return planner::planner_call(policy, ctx, recorder).await;
    }

    if policy.active.is_some() {
        run_active(policy, ctx, recorder).await
    } else {
        planner::planner_call(policy, ctx, recorder).await
    }
}

pub(crate) async fn run_active(
    policy: &mut LoopsPolicy,
    ctx: StepContext<'_>,
    recorder: &dyn Recorder,
) -> Result<Step, agent_types::ModelError> {
    let Some(active) = policy.active.as_ref() else {
        return Err(agent_types::ModelError::BadResponse(
            "loop state vanished".into(),
        ));
    };
    let kind = active.kind.clone();
    let prefix = policy.pending_history.take();
    match kind {
        LoopKind::FillForm(fill_state) => {
            fill::run(policy, ctx, recorder, fill_state, prefix).await
        }
        LoopKind::ScrollTo(scroll_state) => {
            scroll::run(policy, ctx, recorder, scroll_state, prefix).await
        }
    }
}
