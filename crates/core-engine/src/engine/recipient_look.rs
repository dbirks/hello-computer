//! The recipient look: when the engine is about to press Enter or Tab on
//! a bare recipient name, the decider checks whether a list of suggested
//! contacts is open below the field.
//!
//! The check runs only when `[engine] check_recipient` is on, a decider
//! is configured, and a bare name is open. A probability of [`LOOK_MIN`]
//! or more means a list is open and the press resolves the name as
//! today; less means the key still goes down but the name stays open,
//! so the next send is refused. An error, a timeout or a missing answer
//! resolves the name as today: the look never fails the run. The
//! questions, the state line and the trace reasons are the exact words
//! the recipient check works with; the reason prefix lives in
//! [`crate::recipient`].

use std::sync::Arc;

use agent_types::{
    Action, Decider, DecisionRequest, Frame, Key, Question, QuestionKind, Recorder, TraceEvent,
};

use crate::{direct::duration_millis, recipient, split::questions};

use super::state::EventRecorder;

/// The question key the look asks on.
const LIST_QUESTION: &str = "list";

/// The probability the decider must reach for the press to resolve the
/// name: a list of suggested contacts counts as open at half or more.
const LOOK_MIN: f64 = 0.5;

/// Whether an action is a press of Enter or Tab without any modifier:
/// the two keys the look asks about. ctrl+Enter is a send, not a look.
pub(super) fn is_bare_enter_or_tab(action: &Action) -> bool {
    match action {
        Action::Press { combo } => {
            matches!(combo.key, Key::Enter | Key::Tab) && combo.modifiers.is_empty()
        }
        _ => false,
    }
}

/// One look on the frame the decision was made on. Returns true when the
/// open name must stay open across the press. Every path traces exactly
/// one escalation, and a call that came back traces its
/// [`TraceEvent::DeciderTick`] like the aim check does. It takes an
/// [`EventRecorder`] and not the `RunIo`, so the engine can run this
/// future while commands, takeovers and the deadline stay watched over
/// the `io`.
pub(super) async fn look(
    decider: &dyn Decider,
    recorder: &EventRecorder,
    tick: u32,
    frame: &Frame,
    name: &str,
) -> bool {
    match decider.decide(request(frame, name)).await {
        Err(error) => {
            // A timeout or an error never fails the run: the name
            // resolves as today.
            tracing::warn!("the recipient look failed: {error}");
            recorder.record(&TraceEvent::Escalation {
                tick,
                reason: recipient::look_reason("error"),
            });
            false
        }
        Ok(response) => {
            recorder.record(&TraceEvent::DeciderTick {
                tick,
                answers: response.answers.clone(),
                latency_ms: duration_millis(response.latency),
                usage: response.usage,
            });
            match questions::probability(&response, LIST_QUESTION) {
                Ok(probability) if probability >= LOOK_MIN => {
                    recorder.record(&TraceEvent::Escalation {
                        tick,
                        reason: recipient::look_reason("list"),
                    });
                    false
                }
                Ok(_) => {
                    recorder.record(&TraceEvent::Escalation {
                        tick,
                        reason: recipient::look_reason("no list"),
                    });
                    true
                }
                Err(_) => {
                    // A missing or unreadable answer is treated like an
                    // error: the name resolves as today.
                    recorder.record(&TraceEvent::Escalation {
                        tick,
                        reason: recipient::look_reason("error"),
                    });
                    false
                }
            }
        }
    }
}

/// The one question of the look, with the exact words it asks with: the
/// open name in the state line, the question below the field on the
/// decision's own picture.
fn request(frame: &Frame, name: &str) -> DecisionRequest {
    DecisionRequest {
        image: Arc::clone(&frame.image),
        state: format!("The agent typed \"{name}\" into the recipient field of a new email."),
        questions: vec![Question {
            name: LIST_QUESTION.into(),
            instructions: "Is a list of suggested contacts open directly \
                           below the recipient field?"
                .into(),
            kind: QuestionKind::YesNo {
                when_true: Some("A list of suggested contacts is open below the field.".into()),
                when_false: Some("No list of suggested contacts is open below the field.".into()),
            },
        }],
    }
}
