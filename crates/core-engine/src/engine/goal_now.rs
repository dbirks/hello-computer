//! Restating the goal once after a user correction.
//!
//! When the user corrects a running task, the planner has to merge the first
//! goal with the corrections again on every turn, and the merged list tends
//! to shrink to the correction alone. This module makes one extra text-only
//! planner call right after a correction: it writes the full goal as it
//! stands now, and both policies show that text in the prompt, directly
//! under the goal and the user's updates, until the next correction
//! replaces it. The restated goal is an aid to the prompt, never a source
//! of facts: only the user's own words decide what the user gave.

use std::time::{Duration, Instant};

use agent_types::{
    ChatModel, ChatRequest, ChatResponse, ChatRole, ChatTurn, Effort, Recorder, TraceEvent,
};
use serde_json::{Value, json};

use crate::{direct, ledger::Ledger, policy::StepContext};

/// The restated goal is cut at this many words, the ceiling the restatement
/// prompt asks for. A longer answer is cut, not rejected: a shorter current
/// goal beats no line at all.
const MAX_WORDS: usize = 60;

/// The one system prompt of the restatement call. The call carries no
/// screenshot: the goal and the corrections are all it needs.
const RESTATEMENT_PROMPT: &str = "You restate one goal for a desktop agent. \
    The user first gave a goal, then corrected it. Write the goal as it \
    stands now: every part of the first request that still applies, plus \
    the corrections, in at most 60 words. No new details, no steps, no \
    guesses.";

/// How long one restatement call may take. The call must never stall a run,
/// so a slow answer counts as a failure; tests shorten it.
const RESTATEMENT_TIMEOUT: Duration = Duration::from_secs(10);

/// What carries between planner decisions: which corrections the last
/// decision has seen, and the restated goal the prompt shows.
#[derive(Debug)]
pub(crate) struct GoalState {
    /// The `UserUpdate:` lines seen at the last planner decision. A new line
    /// means the user corrected the run since that decision.
    updates: Vec<String>,
    /// The restated goal, kept for the rest of the run, replaced at the next
    /// correction and cleared when a restatement fails: an older text would
    /// contradict the newest correction.
    goal_now: Option<String>,
    /// How long one restatement call may take.
    timeout: Duration,
}

impl Default for GoalState {
    fn default() -> Self {
        Self {
            updates: Vec::new(),
            goal_now: None,
            timeout: RESTATEMENT_TIMEOUT,
        }
    }
}

impl GoalState {
    /// The restated goal for the prompt, when the run has one.
    pub(crate) fn goal_now(&self) -> Option<&str> {
        self.goal_now.as_deref()
    }

    /// Whether the ledger holds user updates the last planner decision has
    /// not seen.
    pub(crate) fn corrected(&self, ledger: &Ledger) -> bool {
        user_updates(ledger) != self.updates
    }

    /// The one extra call after a correction: restate the whole goal and keep
    /// the text for the rest of the run. This must never fail or stall the
    /// run: a failed, timed-out or empty answer clears the text — an older
    /// restatement would contradict the newest correction — and the planner
    /// decision that follows goes on with the goal and the user's updates
    /// alone.
    pub(crate) async fn restatement(
        &mut self,
        planner: &dyn ChatModel,
        ctx: &StepContext<'_>,
        recorder: &dyn Recorder,
    ) {
        let updates = user_updates(ctx.ledger);
        let started = Instant::now();
        let call = planner.complete(request(ctx.goal, &updates));
        let response = match tokio::time::timeout(self.timeout, call).await {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => {
                tracing::warn!("the goal restatement failed: {error}");
                self.goal_now = None;
                return;
            }
            Err(_elapsed) => {
                tracing::warn!("the goal restatement timed out");
                self.goal_now = None;
                return;
            }
        };
        match parse_restatement(&response) {
            Some(goal) => {
                let latency_ms = direct::duration_millis(started.elapsed());
                recorder.record(&TraceEvent::GoalRestated {
                    tick: ctx.tick,
                    goal: goal.clone(),
                    latency_ms,
                });
                self.goal_now = Some(goal);
            }
            None => {
                tracing::warn!("the goal restatement had no usable text");
                self.goal_now = None;
            }
        }
    }

    /// Marks the updates seen by a planner decision that succeeded, so the
    /// same corrections do not trigger a second restatement.
    pub(crate) fn decided(&mut self, ledger: &Ledger) {
        self.updates = user_updates(ledger);
    }
}

/// The `UserUpdate:` lines currently in the ledger. Comparing this list with
/// the one seen at the last planner call detects a user correction.
pub(crate) fn user_updates(ledger: &Ledger) -> Vec<String> {
    ledger
        .lines()
        .iter()
        .filter(|line| line.starts_with("UserUpdate:"))
        .cloned()
        .collect()
}

/// The restatement request: the first goal and all user updates in order,
/// text only, low effort, and a one-field schema.
fn request(goal: &str, updates: &[String]) -> ChatRequest {
    let corrections = updates
        .iter()
        .map(|update| {
            // The "UserUpdate: " prefix is the engine's, not the user's words.
            format!(
                "- {}",
                update.strip_prefix("UserUpdate: ").unwrap_or(update)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let text = format!(
        "First goal: {goal}\n\nThe user then corrected the run. \
         The corrections, in order:\n{corrections}"
    );
    ChatRequest {
        turns: vec![
            ChatTurn::text(ChatRole::System, RESTATEMENT_PROMPT),
            ChatTurn::text(ChatRole::User, text),
        ],
        schema: Some(("goal".into(), schema())),
        effort: Effort::Low,
        // The model spends tokens on reasoning before the answer, so the
        // ceiling must leave room for both; 60 words fit with room to spare.
        max_tokens: 1000,
    }
}

/// The one-field answer schema: the restated goal and nothing else.
fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "goal": {
                "type": "string",
                "description": "The full goal as it stands now, in at most 60 words."
            }
        },
        "required": ["goal"],
        "additionalProperties": false
    })
}

/// The restated goal from an answer: the `goal` field of the JSON, either as
/// parsed JSON or wrapped in prose or a code fence. `None` when the answer
/// has no usable text, which reads as "no restatement".
fn parse_restatement(response: &ChatResponse) -> Option<String> {
    let value = response
        .json
        .clone()
        .or_else(|| direct::response_json(&response.text).ok())?;
    let goal = value.get("goal")?.as_str()?.trim();
    if goal.is_empty() {
        return None;
    }
    Some(
        goal.split_whitespace()
            .take(MAX_WORDS)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// The "Goal now" zone of the planner prompt, directly under the goal and
/// the user's updates. Empty when the run has no restated goal, so a run
/// without corrections keeps its prompt byte for byte. The zone says that
/// the user's own words win: the restatement is a summary, never a source.
pub(crate) fn prompt_zone(goal_now: Option<&str>) -> String {
    let Some(text) = goal_now.map(str::trim).filter(|text| !text.is_empty()) else {
        return String::new();
    };
    format!(
        "\n\nGoal now: {text}\n\
         This restates the goal and the user's updates above. Where it \
         differs from the user's own words, the user's own words win."
    )
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
        time::Duration,
    };

    use agent_types::{Annotation, ChatPart, Frame, ModelError};
    use async_trait::async_trait;
    use image::RgbImage;

    use super::*;

    /// A chat model that answers from a script and records every request.
    /// `delay` makes every answer late, for the timeout test.
    struct ScriptModel {
        responses: Mutex<VecDeque<Result<ChatResponse, ModelError>>>,
        requests: Mutex<Vec<ChatRequest>>,
        delay: Duration,
    }

    impl ScriptModel {
        fn new(responses: Vec<Result<ChatResponse, ModelError>>) -> Arc<Self> {
            Self::with_delay(Duration::ZERO, responses)
        }

        fn with_delay(
            delay: Duration,
            responses: Vec<Result<ChatResponse, ModelError>>,
        ) -> Arc<Self> {
            Arc::new(Self {
                responses: Mutex::new(responses.into()),
                requests: Mutex::new(Vec::new()),
                delay,
            })
        }

        fn requests(&self) -> Vec<ChatRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl ChatModel for ScriptModel {
        fn name(&self) -> &str {
            "script"
        }

        async fn complete(&self, request: ChatRequest) -> Result<ChatResponse, ModelError> {
            self.requests.lock().unwrap().push(request);
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            match self.responses.lock().unwrap().pop_front() {
                Some(result) => result,
                None => Err(ModelError::BadResponse("no scripted answer".into())),
            }
        }
    }

    #[derive(Default)]
    struct RecordingRecorder {
        events: Mutex<Vec<TraceEvent>>,
    }

    impl Recorder for RecordingRecorder {
        fn record(&self, event: &TraceEvent) {
            self.events.lock().unwrap().push(event.clone());
        }

        fn frame(&self, _tick: u32, _frame: &Frame, _note: Option<&Annotation>) {}
    }

    fn answer(goal: &str) -> ChatResponse {
        ChatResponse {
            text: String::new(),
            json: Some(json!({"goal": goal})),
            usage: Default::default(),
            latency: Duration::ZERO,
        }
    }

    fn prose_answer(text: &str) -> ChatResponse {
        ChatResponse {
            text: text.to_owned(),
            json: None,
            usage: Default::default(),
            latency: Duration::ZERO,
        }
    }

    fn frame() -> Frame {
        Frame {
            image: Arc::new(RgbImage::new(2, 2)),
            capture_time: Duration::ZERO,
        }
    }

    fn ctx<'a>(goal: &'a str, ledger: &'a Ledger, frame: &'a Frame) -> StepContext<'a> {
        StepContext {
            goal,
            ledger,
            frame,
            window: None,
            tick: 1,
            last: None,
            effort: Effort::Low,
            turn_limit: None,
        }
    }

    fn user_text(request: &ChatRequest) -> String {
        match &request.turns[1].parts[0] {
            ChatPart::Text(text) => text.clone(),
            ChatPart::Image(_) => panic!("the restatement call has no screenshot"),
        }
    }

    /// A goal state that already shows an older restatement, with a short
    /// timeout, for the failure-path tests.
    fn state_with_old_text() -> GoalState {
        GoalState {
            updates: Vec::new(),
            goal_now: Some("the old text".into()),
            timeout: Duration::from_millis(50),
        }
    }

    #[test]
    fn the_request_is_text_only_low_effort_and_one_field() {
        let request = request(
            "read the stories",
            &["UserUpdate: save the first one".to_owned()],
        );
        assert_eq!(request.effort, Effort::Low);
        assert_eq!(request.max_tokens, 1000);
        for turn in &request.turns {
            for part in &turn.parts {
                assert!(
                    !matches!(part, ChatPart::Image(_)),
                    "the restatement call carries no screenshot"
                );
            }
        }
        let (name, body) = request.schema.as_ref().unwrap();
        assert_eq!(name, "goal");
        assert_eq!(body["required"], json!(["goal"]));
        assert_eq!(body["additionalProperties"], json!(false));
        let text = user_text(&request);
        assert!(text.contains("read the stories"), "{text}");
        assert!(text.contains("save the first one"), "{text}");
        // The engine's own prefix is not the user's words.
        assert!(!text.contains("UserUpdate:"), "{text}");
    }

    #[test]
    fn the_updates_travel_in_order_without_the_engine_prefix() {
        let request = request(
            "the goal",
            &["UserUpdate: one".to_owned(), "UserUpdate: two".to_owned()],
        );
        let text = user_text(&request);
        let first = text.find("one").unwrap();
        let second = text.find("two").unwrap();
        assert!(first < second, "{text}");
        assert!(!text.contains("UserUpdate:"), "{text}");
    }

    #[test]
    fn the_answer_is_read_from_json_and_from_wrapped_text() {
        assert_eq!(
            parse_restatement(&answer("the whole goal")).as_deref(),
            Some("the whole goal")
        );
        assert_eq!(
            parse_restatement(&prose_answer("Sure: {\"goal\": \"the whole goal\"}")).as_deref(),
            Some("the whole goal")
        );
    }

    #[test]
    fn an_empty_or_missing_goal_is_no_restatement() {
        for response in [
            answer(""),
            answer("   "),
            prose_answer("{\"other\": \"x\"}"),
            prose_answer("plain prose with no JSON"),
        ] {
            assert_eq!(parse_restatement(&response), None);
        }
    }

    #[test]
    fn the_restatement_is_cut_at_sixty_words() {
        let long = (1..=80)
            .map(|number| format!("word{number}"))
            .collect::<Vec<_>>()
            .join(" ");
        let parsed = parse_restatement(&answer(&long)).unwrap();
        assert_eq!(parsed.split_whitespace().count(), MAX_WORDS);
        assert!(parsed.starts_with("word1"), "{parsed}");
        assert!(parsed.ends_with("word60"), "{parsed}");
    }

    #[test]
    fn the_zone_appears_only_with_a_restatement() {
        assert_eq!(prompt_zone(None), "");
        assert_eq!(prompt_zone(Some("  ")), "");
        let zone = prompt_zone(Some("the whole goal"));
        assert!(zone.starts_with("\n\nGoal now: the whole goal\n"), "{zone}");
        assert!(zone.contains("the user's own words win"), "{zone}");
    }

    #[test]
    fn the_zone_stays_small_for_a_sixty_word_goal() {
        // The restatement prompt asks for at most 60 words, and the parser
        // cuts at 60, so this is the largest zone a run can show. The
        // ceiling leaves room for the note and a little wording drift, and
        // catches a zone that quietly grows.
        let long = (1..=60)
            .map(|number| format!("word{number}"))
            .collect::<Vec<_>>()
            .join(" ");
        let zone = prompt_zone(Some(&long));
        let tokens = zone.chars().count() / 4;
        assert!(zone.chars().count() < 700, "{} chars", zone.chars().count());
        assert!(tokens < 175, "~{tokens} tokens");
    }

    #[tokio::test]
    async fn the_goal_state_replaces_the_text_at_the_next_correction() {
        let mut state = GoalState::default();
        let frame = frame();
        let mut ledger = Ledger::new();
        let recorder = RecordingRecorder::default();
        let model = ScriptModel::new(vec![Ok(answer("the restated goal"))]);

        // No updates yet: no correction, and no call.
        assert!(!state.corrected(&ledger));
        assert_eq!(state.goal_now(), None);

        // A correction arrives: one restatement, kept for the run.
        ledger.push("UserUpdate: save the first one");
        assert!(state.corrected(&ledger));
        state
            .restatement(
                &*model,
                &ctx("read the stories", &ledger, &frame),
                &recorder,
            )
            .await;
        assert_eq!(state.goal_now(), Some("the restated goal"));
        assert!(matches!(
            recorder.events.lock().unwrap().as_slice(),
            [TraceEvent::GoalRestated { .. }]
        ));

        // The planner decision marks the updates seen; the text stays.
        state.decided(&ledger);
        assert!(!state.corrected(&ledger));
        assert_eq!(state.goal_now(), Some("the restated goal"));

        // A second correction, and the restatement call fails: the text is
        // cleared, because an older goal would contradict the newest
        // correction, and no second event is recorded. The run goes on.
        ledger.push("UserUpdate: and keep the notes");
        assert!(state.corrected(&ledger));
        state
            .restatement(
                &*model,
                &ctx("read the stories", &ledger, &frame),
                &recorder,
            )
            .await;
        assert_eq!(state.goal_now(), None);
        assert_eq!(recorder.events.lock().unwrap().len(), 1);
        // The failed call still saw every update in order.
        let requests = model.requests();
        let text = user_text(&requests[1]);
        assert!(text.contains("save the first one"), "{text}");
        assert!(text.contains("and keep the notes"), "{text}");

        // A third correction with a working answer sets the new text.
        let model = ScriptModel::new(vec![Ok(answer("the new restated goal"))]);
        state
            .restatement(
                &*model,
                &ctx("read the stories", &ledger, &frame),
                &recorder,
            )
            .await;
        assert_eq!(state.goal_now(), Some("the new restated goal"));
        assert_eq!(recorder.events.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_slow_answer_times_out_and_clears_the_text() {
        // The call must not stall the run: past the timeout the answer is
        // dropped and the text clears, even though the model would answer
        // much later.
        let mut state = state_with_old_text();
        let frame = frame();
        let mut ledger = Ledger::new();
        ledger.push("UserUpdate: save the first one");
        let recorder = RecordingRecorder::default();
        let model =
            ScriptModel::with_delay(Duration::from_secs(30), vec![Ok(answer("far too late"))]);
        state
            .restatement(
                &*model,
                &ctx("read the stories", &ledger, &frame),
                &recorder,
            )
            .await;
        assert_eq!(state.goal_now(), None);
        assert!(recorder.events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_empty_answer_clears_the_text() {
        // An answer with no usable goal text counts as a failure, and the
        // older text must not stay on screen.
        let mut state = state_with_old_text();
        let frame = frame();
        let mut ledger = Ledger::new();
        ledger.push("UserUpdate: save the first one");
        let recorder = RecordingRecorder::default();
        let model = ScriptModel::new(vec![Ok(answer("   "))]);
        state
            .restatement(
                &*model,
                &ctx("read the stories", &ledger, &frame),
                &recorder,
            )
            .await;
        assert_eq!(state.goal_now(), None);
        assert!(recorder.events.lock().unwrap().is_empty());
    }
}
