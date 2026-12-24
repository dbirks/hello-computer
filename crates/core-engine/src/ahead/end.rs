//! Part B: the announced end. The planner says in `proof` what will be
//! visible when its last step completes the whole goal; the decision model
//! answers one batched question set about the settled screen, and the run
//! ends as done only when the screen agrees.

use std::sync::Arc;

use agent_types::{
    Decider, DecisionRequest, DecisionResponse, ModelError, Question, QuestionKind, Recorder,
    TraceEvent,
};

use crate::{direct, policy::StepContext, split::questions};

/// The proof must be at least this visible to end the run.
pub(crate) const END_PROOF_MIN: f64 = 0.95;
/// At most this much failure may show on the screen to end the run.
pub(crate) const END_FAILED_MAX: f64 = 0.10;
/// At most this much open work may remain to end the run.
pub(crate) const END_OPEN_MAX: f64 = 0.20;

/// The proof ceiling the prompt states, in words.
pub(crate) const MAX_PROOF_WORDS: usize = 12;

pub(crate) enum Outcome {
    /// All three answers pass: the run ends here.
    Done,
    /// The three probabilities, for the `end_not_seen` reason.
    NotSeen(String),
}

/// One batched request: is the proof visible, does anything on the screen
/// say the goal failed, and is something else the user asked for still
/// open. The goal and the window ride along as the text context.
pub(crate) fn request(ctx: &StepContext, proof: &str) -> DecisionRequest {
    let window = ctx
        .window
        .map(|window| window.title.as_str())
        .unwrap_or("unknown");
    DecisionRequest {
        image: Arc::clone(&ctx.frame.image),
        state: format!("Goal: {}\nWindow: {}", ctx.goal, window),
        questions: vec![
            Question {
                name: "proof".into(),
                instructions: format!("Is this visible on the screen: {proof}?"),
                kind: QuestionKind::YesNo {
                    when_true: Some("It is clearly visible.".into()),
                    when_false: Some("It is missing or not yet visible.".into()),
                },
            },
            Question {
                name: "failed".into(),
                instructions: "Does anything on the screen say the goal failed, such as an error message or a wrong result?"
                    .into(),
                kind: QuestionKind::YesNo {
                    when_true: Some("Something says it failed.".into()),
                    when_false: Some("Nothing says it failed.".into()),
                },
            },
            Question {
                name: "open".into(),
                instructions: "Is something else the user asked for still open, such as an empty field or an unclicked button?"
                    .into(),
                kind: QuestionKind::YesNo {
                    when_true: Some("Something is still open.".into()),
                    when_false: Some("Nothing else is open.".into()),
                },
            },
        ],
    }
}

/// The three answers against the three named thresholds. A missing answer
/// or a value outside 0..=1 is a bad response, and the caller falls back
/// to the planner rather than ending the run on a guess.
pub(crate) fn interpret(response: &DecisionResponse) -> Result<Outcome, ModelError> {
    let proof = questions::probability(response, "proof")?;
    let failed = questions::probability(response, "failed")?;
    let open = questions::probability(response, "open")?;
    if proof >= END_PROOF_MIN && failed <= END_FAILED_MAX && open <= END_OPEN_MAX {
        Ok(Outcome::Done)
    } else {
        Ok(Outcome::NotSeen(format!(
            "proof {proof:.2}, failed {failed:.2}, open {open:.2}"
        )))
    }
}

/// The one plain sentence the run ends with, made by code from the goal
/// and the proof the decision model confirmed. Never a model sentence:
/// the user hears what was asked for and what the screen now shows.
pub(crate) fn done_message(goal: &str, proof: &str) -> String {
    format!("Done: {goal}, and {proof}.")
}

/// The one batched decision-model call of part B, traced like every other.
/// `None` means the end was not seen, or the check itself failed; the
/// caller then asks the planner as usual. A missing decision model never
/// happens here: part B is off without one, so no proof can be pending.
pub(crate) async fn check(
    decider: Option<&Arc<dyn Decider>>,
    proof: &str,
    ctx: &StepContext<'_>,
    recorder: &dyn Recorder,
) -> Option<String> {
    let decider = decider?;
    match decider.decide(request(ctx, proof)).await {
        Ok(response) => {
            recorder.record(&TraceEvent::DeciderTick {
                tick: ctx.tick,
                answers: response.answers.clone(),
                latency_ms: direct::duration_millis(response.latency),
                usage: response.usage,
            });
            match interpret(&response) {
                Ok(Outcome::Done) => Some(done_message(ctx.goal, proof)),
                Ok(Outcome::NotSeen(numbers)) => {
                    recorder.record(&TraceEvent::Escalation {
                        tick: ctx.tick,
                        reason: format!("end_not_seen ({numbers})"),
                    });
                    None
                }
                Err(error) => {
                    tracing::warn!("the end check did not parse: {error}");
                    recorder.record(&TraceEvent::Escalation {
                        tick: ctx.tick,
                        reason: "end_not_seen (unreadable answer)".into(),
                    });
                    None
                }
            }
        }
        Err(error) => {
            tracing::warn!("the end check failed: {error}");
            recorder.record(&TraceEvent::Escalation {
                tick: ctx.tick,
                reason: "end_not_seen (decider error)".into(),
            });
            None
        }
    }
}
