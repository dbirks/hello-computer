//! The bookkeeping one action's result goes through, as a value. The loop
//! applies it once through `finish_action`; head start computes the plan of
//! the early picture and the plan of the settled picture and keeps the early
//! answer only when the two are equal, so the plan has to be a value it can
//! compare.

use agent_types::{Action, Effort};

use super::{
    action::same_action,
    progress::{ActionProgress, action_wording},
    state::{Mistake, RunState},
};
use crate::policy::{LastAction, action_label, action_phrase};

/// What one action's progress does to the run, computed without tracing or
/// mutating: the ledger lines in push order, the escalation to trace between
/// them, and every counter the run keeps. Head start computes the plan of
/// the early picture and the plan of the settled picture and keeps the early
/// answer only when the two are equal, so the plan is a value and
/// `finish_action` applies it once, for real.
#[derive(PartialEq)]
pub(super) struct FinishPlan {
    /// `MISTAKE: repeated ...`, pushed when the same action failed the same
    /// way before; it comes first.
    pub(super) repeated_line: Option<String>,
    /// `MISTAKE: ... changed nothing.`, pushed when the no-progress limit is
    /// hit; it comes after the escalation.
    pub(super) stale_line: Option<String>,
    /// The `Did:` line, with the note when the note is new.
    pub(super) did_line: String,
    /// Trace an `escalation` with reason `no_visual_change` between the two
    /// mistake lines, when the no-progress limit is hit.
    pub(super) escalation: bool,
    pub(super) last: LastAction,
    pub(super) effort: Effort,
    pub(super) no_progress: u32,
    pub(super) escalations: u32,
    pub(super) previous_mistake: Option<Mistake>,
    pub(super) last_note: Option<String>,
    /// The reason that ends the run when three escalations stack up.
    pub(super) failure: Option<String>,
}

/// The bookkeeping `finish_action` does, as a value. `limit` is the run's
/// `no_progress_limit`; the state contributes only its current counters and
/// notes, never anything it writes.
pub(super) fn finish_plan(
    action: &Action,
    target: &str,
    note: Option<&String>,
    progress: &ActionProgress,
    limit: u32,
    state: &RunState,
) -> FinishPlan {
    let counts_for_progress = !matches!(action, Action::Hover { .. } | Action::Wait { .. });
    let mut repeated_line = None;
    let mut stale_line = None;
    let mut escalation = false;
    let mut effort = state.effort;
    let mut no_progress = state.no_progress;
    let mut escalations = state.escalations;
    let mut previous_mistake = state.previous_mistake.clone();
    let mut failure = None;

    if progress.visually_changed {
        no_progress = 0;
        escalations = 0;
        previous_mistake = None;
    } else if counts_for_progress {
        let repeated = previous_mistake
            .as_ref()
            .is_some_and(|previous| same_action(&previous.action, action));
        if repeated {
            repeated_line = Some(format!(
                "MISTAKE: repeated {} on \"{}\".",
                action_label(action),
                target
            ));
            effort = Effort::High;
        }
        previous_mistake = Some(Mistake {
            action: action.clone(),
        });
        no_progress = no_progress.saturating_add(1);
        if no_progress >= limit {
            escalations = escalations.saturating_add(1);
            no_progress = 0;
            escalation = true;
            stale_line = Some(format!(
                "MISTAKE: {} on \"{}\" changed nothing.",
                action_label(action),
                target
            ));
            effort = Effort::High;
            if escalations >= 3 {
                failure = Some("three no-progress escalations in a row".into());
            }
        }
    }

    let last = LastAction::new(action.clone(), target, progress.changed);
    let mut did_line = format!(
        "Did: {}. {}",
        action_phrase(action, target),
        action_wording(action, progress)
    );
    let note = note.filter(|note| !note.trim().is_empty());
    let repeated_note = note
        .as_ref()
        .is_some_and(|note| state.last_note.as_ref() == Some(note));
    let last_note;
    if let Some(note) = note {
        if !repeated_note {
            did_line.push(' ');
            did_line.push_str(note);
        }
        last_note = Some(note.clone());
    } else {
        last_note = None;
    }

    FinishPlan {
        repeated_line,
        stale_line,
        did_line,
        escalation,
        last,
        effort,
        no_progress,
        escalations,
        previous_mistake,
        last_note,
        failure,
    }
}
