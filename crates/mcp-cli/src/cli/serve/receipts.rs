//! Receipts for delivered voice calls: what a finished run means for the
//! voice model, and how a receipt reaches it.

use agent_types::SessionStatus;
use model_clients::voice::TaskEnd;

use super::VoiceTaskSession;

/// Sends one receipt; a failure is logged, the run goes on either way.
pub(super) async fn report_end(
    session: &mut dyn VoiceTaskSession,
    call_id: &str,
    end: TaskEnd,
    detail: &str,
) {
    if let Err(error) = session.report_task_end(call_id, end, detail).await {
        tracing::warn!("could not report the end of a voice task: {error}");
    }
}

/// Maps a finished run onto the receipt: the task end and one short
/// factual sentence, fixed per outcome so it never carries paths or
/// private text beyond what the run already told the user.
pub(super) fn task_end_for(status: &SessionStatus) -> Option<(TaskEnd, &'static str)> {
    match status {
        SessionStatus::Done { .. } => Some((TaskEnd::Done, "the task finished")),
        SessionStatus::NeedsUser { .. } => {
            Some((TaskEnd::Done, "the task ended and needs the user"))
        }
        SessionStatus::Failed { .. } => Some((TaskEnd::Failed, "the task failed")),
        SessionStatus::Cancelled => Some((TaskEnd::Stopped, "the task was stopped")),
        // Not terminal: the run is still going, including while it waits
        // for a confirmation or an answer.
        SessionStatus::Idle
        | SessionStatus::Running
        | SessionStatus::Paused
        | SessionStatus::AwaitingConfirmation { .. } => None,
    }
}
