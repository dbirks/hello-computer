// Replay-with-growing tests: the recipe hands over to the growing conversation.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::{Arc, Mutex};

use agent_types::{
    Action, ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, ModelError, MouseButton,
    NormPoint, Usage,
};
use async_trait::async_trait;
use common::*;
use core_engine::{DirectPolicy, GrowingPolicy, LastAction, Ledger, Policy, ReplayPolicy, Step};
use replay_support::*;
use serde_json::json;

/// One line of the ledger per recipe step, the way the engine records them.
fn did(step: &str) -> String {
    format!("Did: click \"{step}\". Screen changed.")
}

fn is_assistant(turn: &agent_types::ChatTurn) -> bool {
    turn.role == ChatRole::Assistant
}

/// The text of every text part of the last user turn.
fn last_user_text(request: &ChatRequest) -> String {
    request
        .turns
        .last()
        .unwrap()
        .parts
        .iter()
        .filter_map(|part| match part {
            ChatPart::Text(text) => Some(text.as_str()),
            ChatPart::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The delta block of a continuation request: the lines after
/// "New since last turn:", in order. Empty for a fresh request.
fn delta_lines(request: &ChatRequest) -> Vec<String> {
    let Some(ChatPart::Text(text)) = request.turns.last().unwrap().parts.first() else {
        return Vec::new();
    };
    let Some(rest) = text.strip_prefix("New since last turn:\n") else {
        return Vec::new();
    };
    rest.split('\n').map(str::to_owned).collect()
}

fn image_count(request: &ChatRequest) -> usize {
    request
        .turns
        .iter()
        .map(|turn| {
            turn.parts
                .iter()
                .filter(|part| matches!(part, ChatPart::Image(_)))
                .count()
        })
        .sum()
}

fn count_images(text: &str, needle: &str) -> usize {
    text.matches(needle).count()
}

/// A comparable fingerprint of a request: the roles, the text zones, one
/// marker per picture and the schema, effort and token limit. Two runs that
/// send the same requests have the same fingerprint.
fn fingerprint(request: &ChatRequest) -> String {
    let mut out = String::new();
    for turn in &request.turns {
        out.push_str(&format!("{:?}:", turn.role));
        for part in &turn.parts {
            match part {
                ChatPart::Text(text) => out.push_str(&format!("text({text})")),
                ChatPart::Image(_) => out.push_str("image"),
            }
        }
    }
    out.push_str(&format!(
        "|schema:{:?}|effort:{:?}|max:{}",
        request.schema.as_ref().map(|(name, _)| name),
        request.effort,
        request.max_tokens
    ));
    out
}

fn click_action() -> Action {
    Action::Click {
        at: NormPoint::new(0.5, 0.5),
        button: MouseButton::Left,
        count: 1,
    }
}

/// An inner policy that records what the engine reports through
/// `action_not_run` and `summarize`, so the tests can assert the handover
/// passes both on.
struct CountingInner {
    not_run: Arc<Mutex<usize>>,
    summaries: Arc<Mutex<usize>>,
}

impl CountingInner {
    fn new() -> (Self, Arc<Mutex<usize>>, Arc<Mutex<usize>>) {
        let not_run = Arc::new(Mutex::new(0));
        let summaries = Arc::new(Mutex::new(0));
        (
            Self {
                not_run: Arc::clone(&not_run),
                summaries: Arc::clone(&summaries),
            },
            not_run,
            summaries,
        )
    }
}

#[async_trait]
impl Policy for CountingInner {
    fn name(&self) -> &str {
        "counting-inner"
    }

    fn system_prompt(&self) -> &str {
        "inner prompt"
    }

    async fn next_step(
        &mut self,
        _ctx: core_engine::StepContext<'_>,
        _recorder: &dyn agent_types::Recorder,
    ) -> Result<Step, ModelError> {
        Ok(Step::Act {
            action: click_action(),
            target: "Inner step".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        })
    }

    async fn summarize(&mut self, _lines: &[String]) -> Result<String, ModelError> {
        *self.summaries.lock().unwrap() += 1;
        Ok("summary".into())
    }

    fn action_not_run(&mut self) {
        *self.not_run.lock().unwrap() += 1;
    }
}
#[tokio::test]
async fn off_every_request_is_a_fresh_direct_policy_request() {
    // The same scenario twice: once with the default construction, once with
    // an explicit DirectPolicy as the inner policy. The requests of the two
    // runs must be identical: off, the option changes nothing.
    let steps = || vec![recipe_step("Add to cart button", false)];
    let frame = frame(0);
    let ledger = Ledger::new();
    let last = LastAction::new(click_action(), "Unrelated", 0.2);
    let recorder = FakeRecorder::default();

    let planner_a = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Unrelated"),
        direct_answer("click", "Other"),
    ]));
    let mut policy_a = ReplayPolicy::new(
        Arc::clone(&planner_a) as Arc<dyn ChatModel>,
        ScriptedDecider::new(vec![covered(), covered()]),
        Some(recipe("same", steps())),
    );
    let first = policy_a
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Unrelated");
    let second = policy_a
        .next_step(context("same", &ledger, &frame, 1, Some(&last)), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&second), "Other");
    // Off: the outer policy answers with the base instructions, as before.
    assert_eq!(policy_a.system_prompt(), core_engine::direct::SYSTEM_PROMPT);

    let planner_b = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Unrelated"),
        direct_answer("click", "Other"),
    ]));
    let mut policy_b = ReplayPolicy::new(
        Arc::clone(&planner_b) as Arc<dyn ChatModel>,
        ScriptedDecider::new(vec![covered(), covered()]),
        Some(recipe("same", steps())),
    )
    .with_planner_policy(Box::new(DirectPolicy::new(
        Arc::clone(&planner_b) as Arc<dyn ChatModel>
    )));
    policy_b
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    policy_b
        .next_step(context("same", &ledger, &frame, 1, Some(&last)), &recorder)
        .await
        .unwrap();

    let requests_a = planner_a.requests();
    let requests_b = planner_b.requests();
    assert_eq!(requests_a.len(), 2);
    assert_eq!(requests_a.len(), requests_b.len());
    for (a, b) in requests_a.iter().zip(&requests_b) {
        assert_eq!(fingerprint(a), fingerprint(b));
    }
    // Every request is a fresh one: two turns, no earlier answer, one picture.
    for request in &requests_a {
        assert_eq!(request.turns.len(), 2);
        assert!(!request.turns.iter().any(is_assistant));
        assert_eq!(image_count(request), 1);
    }
}

#[tokio::test]
async fn on_the_handover_keeps_the_conversation_across_the_recipe() {
    // A recipe of four steps. Step 2 fails its check and goes to the inner
    // growing policy; steps 3 and 4 run from the recipe; after the recipe
    // is exhausted the inner policy continues its own conversation.
    let planner_answer = direct_answer("click", "Step two");
    let planner = Arc::new(FakeChatModel::from_json(vec![
        planner_answer.clone(),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![pass(), covered(), pass(), pass()]);
    let mut policy = ReplayPolicy::new(
        Arc::clone(&planner) as Arc<dyn ChatModel>,
        decider,
        Some(recipe(
            "same",
            vec![
                recipe_step("Step one", false),
                recipe_step("Step two", false),
                recipe_step("Step three", false),
                recipe_step("Step four", false),
            ],
        )),
    )
    .with_planner_policy(Box::new(GrowingPolicy::new(
        Arc::clone(&planner) as Arc<dyn ChatModel>,
        8,
    )));
    let frame = frame(0);
    let mut ledger = Ledger::new();
    let recorder = FakeRecorder::default();

    // Turn 0: recipe step 1 runs.
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Step one");
    ledger.push(did("Step one"));

    // Turn 1: step 2 is covered, so the inner policy takes the turn. Its
    // first request is a fresh one.
    let second = policy
        .next_step(
            context(
                "same",
                &ledger,
                &frame,
                1,
                Some(&LastAction::new(click_action(), "Step one", 0.2)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&second), "Step two");
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].turns.len(), 2);
    assert!(!requests[0].turns.iter().any(is_assistant));
    assert_eq!(image_count(&requests[0]), 1);
    assert!(last_user_text(&requests[0]).contains(&did("Step one")));
    ledger.push(did("Step two"));

    // Turn 2: the planner's answer is confirmed as step 2; step 3 runs.
    let third = policy
        .next_step(
            context(
                "same",
                &ledger,
                &frame,
                2,
                Some(&LastAction::new(click_action(), "Step two", 0.2)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&third), "Step three");
    ledger.push(did("Step three"));

    // Turn 3: step 4 runs.
    let fourth = policy
        .next_step(
            context(
                "same",
                &ledger,
                &frame,
                3,
                Some(&LastAction::new(click_action(), "Step three", 0.2)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&fourth), "Step four");
    ledger.push(did("Step four"));

    // Turn 4: the recipe is exhausted. The inner policy continues its
    // conversation: the earlier answer word for word, and every ledger line
    // since its last request exactly once.
    let last = policy
        .next_step(
            context(
                "same",
                &ledger,
                &frame,
                4,
                Some(&LastAction::new(click_action(), "Step four", 0.2)),
            ),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(last, Step::Done { .. }));
    let requests = planner.requests();
    assert_eq!(requests.len(), 2);
    let continuation = &requests[1];
    // The conversation so far: system, the first user turn, the first
    // answer, and the new user turn.
    assert_eq!(continuation.turns.len(), 4);
    assert!(is_assistant(&continuation.turns[2]));
    match &continuation.turns[2].parts[0] {
        ChatPart::Text(text) => assert_eq!(text, &planner_answer.to_string()),
        other => panic!("the earlier answer is not a text part: {other:?}"),
    }
    // The delta holds the lines of steps 2, 3 and 4, each exactly once,
    // and nothing the first request already carried.
    assert_eq!(
        delta_lines(continuation),
        vec![did("Step two"), did("Step three"), did("Step four")]
    );
    let tail = last_user_text(continuation);
    assert!(!tail.contains(&did("Step one")));
    assert_eq!(count_images(&tail, "New since last turn:"), 1);
}

#[tokio::test]
async fn a_user_correction_starts_the_inner_policy_afresh() {
    // A correction drops the recipe; the inner growing policy starts afresh
    // with the corrected goal.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        json!({"goal": "corrected goal"}),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(Vec::new());
    let mut policy = ReplayPolicy::new(
        Arc::clone(&planner) as Arc<dyn ChatModel>,
        decider,
        Some(recipe("same", vec![recipe_step("Recipe button", false)])),
    )
    .with_planner_policy(Box::new(GrowingPolicy::new(
        Arc::clone(&planner) as Arc<dyn ChatModel>,
        8,
    )));
    let frame = frame(0);
    let mut ledger = Ledger::new();
    ledger.push("UserUpdate: use the corrected goal");
    let recorder = FakeRecorder::default();
    let step = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    let requests = planner.requests();
    assert_eq!(requests.len(), 2);
    // The restatement call, then the fresh decision request.
    assert_eq!(requests[0].schema.as_ref().unwrap().0, "goal");
    let fresh = &requests[1];
    assert_eq!(fresh.turns.len(), 2);
    assert!(!fresh.turns.iter().any(is_assistant));
    assert_eq!(image_count(fresh), 1);
    assert!(last_user_text(fresh).contains("Goal now: corrected goal"));
}

#[tokio::test]
async fn a_skipped_step_from_the_inner_policy_reaches_it() {
    // A recipe step the engine skipped: the report goes to the recipe only.
    let (inner, not_run, _) = CountingInner::new();
    let mut policy = ReplayPolicy::new(
        Arc::new(FakeChatModel::new(Vec::new())) as Arc<dyn ChatModel>,
        ScriptedDecider::new(vec![pass(), pass()]),
        Some(recipe("same", vec![recipe_step("Step one", false)])),
    )
    .with_planner_policy(Box::new(inner));
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "Step one");
    policy.action_not_run();
    assert_eq!(*not_run.lock().unwrap(), 0);
    // The recipe went back, so the next turn asks for the same step.
    let again = policy
        .next_step(context("same", &ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&again), "Step one");
}

#[tokio::test]
async fn a_skipped_step_of_the_inner_policy_while_the_recipe_runs_reaches_it() {
    // A fallback step the engine skipped: the report reaches the inner
    // policy, which proposed it.
    let (inner, not_run, _) = CountingInner::new();
    let mut policy = ReplayPolicy::new(
        Arc::new(FakeChatModel::new(Vec::new())) as Arc<dyn ChatModel>,
        ScriptedDecider::new(vec![covered()]),
        Some(recipe("same", vec![recipe_step("Step one", false)])),
    )
    .with_planner_policy(Box::new(inner));
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let step = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "Inner step");
    policy.action_not_run();
    assert_eq!(*not_run.lock().unwrap(), 1);
}

#[tokio::test]
async fn a_skipped_step_after_the_recipe_was_dropped_reaches_the_inner_policy() {
    // After the recipe is exhausted every turn comes from the inner policy;
    // a skip still reaches it.
    let (inner, not_run, _) = CountingInner::new();
    let mut policy = ReplayPolicy::new(
        Arc::new(FakeChatModel::new(Vec::new())) as Arc<dyn ChatModel>,
        ScriptedDecider::new(vec![pass()]),
        Some(recipe("same", vec![recipe_step("Step one", false)])),
    )
    .with_planner_policy(Box::new(inner));
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    // The recipe is exhausted: the inner policy answers.
    let step = policy
        .next_step(context("same", &ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "Inner step");
    policy.action_not_run();
    assert_eq!(*not_run.lock().unwrap(), 1);
}

#[tokio::test]
async fn the_inner_policy_hears_the_system_prompt_and_the_compaction() {
    // Everything the engine asks of the outer policy that depends on the
    // inner one is passed on.
    let (inner, _, summaries) = CountingInner::new();
    let mut policy = ReplayPolicy::new(
        Arc::new(FakeChatModel::new(Vec::new())) as Arc<dyn ChatModel>,
        ScriptedDecider::new(Vec::new()),
        None,
    )
    .with_planner_policy(Box::new(inner));
    assert_eq!(policy.system_prompt(), "inner prompt");
    let summary = policy.summarize(&["a line".to_owned()]).await.unwrap();
    assert_eq!(summary, "summary");
    assert_eq!(*summaries.lock().unwrap(), 1);
}

#[tokio::test]
async fn after_the_ledger_was_compacted_the_inner_policy_starts_afresh() {
    // The growing policy sees turns between which recipe steps ran. After a
    // compaction its ledger is no longer a prefix of the engine's, so it
    // must not try to append a delta: the next request is a fresh one.
    let planner = Arc::new(FakeChatModel::new(vec![
        json_response(direct_answer("click", "After")),
        // The compaction call of the inner policy answers in plain text.
        ChatResponse {
            text: "the run compacted".into(),
            json: None,
            usage: Usage::default(),
            latency: std::time::Duration::ZERO,
        },
        json_response(direct_answer("done", "")),
    ]));
    let mut policy = ReplayPolicy::new(
        Arc::clone(&planner) as Arc<dyn ChatModel>,
        ScriptedDecider::new(vec![pass()]),
        Some(recipe("same", vec![recipe_step("Step one", false)])),
    )
    .with_planner_policy(Box::new(GrowingPolicy::new(
        Arc::clone(&planner) as Arc<dyn ChatModel>,
        8,
    )));
    let frame = frame(0);
    let mut ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    ledger.push(did("Step one"));
    // The recipe is exhausted: the inner policy answers from a fresh request.
    let step = policy
        .next_step(context("same", &ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "After");
    // The engine compacts: the policy summarizes, the ledger changes in place.
    let lines = ledger.lines().to_vec();
    let summary = policy.summarize(&lines).await.unwrap();
    assert!(!summary.is_empty());
    ledger.compact(&summary);
    // The next inner request is fresh again: no delta, no earlier answer.
    let step = policy
        .next_step(context("same", &ledger, &frame, 2, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    let requests = planner.requests();
    // The three model calls: the fresh inner request, the compaction call,
    // and the fresh inner request after it.
    assert_eq!(requests.len(), 3);
    let after = requests.last().unwrap();
    assert_eq!(after.turns.len(), 2);
    assert!(!after.turns.iter().any(is_assistant));
    assert!(delta_lines(after).is_empty());
}
