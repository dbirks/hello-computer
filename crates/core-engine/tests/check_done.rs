// The done-check tests use only the scripted fakes in `common`.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use agent_types::{
    Action, ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, Effort, Frame, ModelError,
    TraceEvent,
};
use async_trait::async_trait;
use common::*;
use core_engine::{GrowingPolicy, Ledger, Policy, Step, StepContext};
use serde_json::{Value, json};

/// The one question of the extra call, word for word; the test file holds
/// its own copy, so a wording change in the policy fails here too.
const CHECK_MESSAGE: &str = "Before the task ends: go through the goal part by part, with the user's later changes. For each part, which step above or what on the screenshot shows that it is done? A change to one part leaves the other parts as they were. If a part is missing, choose the next action for it now. If every part is done, answer \"done\" again with the final message.";

/// A goal with several parts: a number word and a connector.
const PARTS_GOAL: &str = "Read the three most-read stories and save the second one";
/// A goal with one part: no comma, no connector, no number word.
const ONE_PART_GOAL: &str = "Save the story";

fn done_answer(message: &str) -> Value {
    json!({
        "seen": "the screen",
        "progress": "",
        "action": "done",
        "target": "",
        "x": 0,
        "y": 0,
        "text": message,
        "risky": false
    })
}

fn wait_answer(label: &str) -> Value {
    json!({
        "seen": label,
        "progress": label,
        "action": "wait",
        "target": label,
        "x": 0,
        "y": 0,
        "text": "",
        "risky": false
    })
}

fn click_answer(target: &str) -> Value {
    json!({
        "seen": "the screen",
        "progress": "",
        "action": "click",
        "target": target,
        "x": 500,
        "y": 500,
        "text": "",
        "risky": false
    })
}

fn context<'a>(goal: &'a str, ledger: &'a Ledger, frame: &'a Frame, tick: u32) -> StepContext<'a> {
    StepContext {
        goal,
        ledger,
        frame,
        window: None,
        tick,
        last: None,
        effort: Effort::Low,
        turn_limit: Some(20),
    }
}

fn turn_text(turn: &agent_types::ChatTurn) -> String {
    turn.parts
        .iter()
        .filter_map(|part| match part {
            ChatPart::Text(text) => Some(text.as_str()),
            ChatPart::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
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

fn assert_prefix(before: &ChatRequest, after: &ChatRequest) {
    assert!(after.turns.len() >= before.turns.len());
    for (expected, actual) in before.turns.iter().zip(&after.turns) {
        assert_eq!(expected.role, actual.role);
        assert_eq!(expected.parts.len(), actual.parts.len());
        for (expected, actual) in expected.parts.iter().zip(&actual.parts) {
            match (expected, actual) {
                (ChatPart::Text(expected), ChatPart::Text(actual)) => {
                    assert_eq!(expected, actual);
                }
                (ChatPart::Image(expected), ChatPart::Image(actual)) => {
                    assert!(Arc::ptr_eq(expected, actual));
                }
                _ => panic!("message part changed kind"),
            }
        }
    }
}

fn assert_newest_image(request: &ChatRequest, frame: &Frame) {
    match request.turns.last().unwrap().parts.last().unwrap() {
        ChatPart::Image(image) => assert!(Arc::ptr_eq(image, &frame.image)),
        ChatPart::Text(_) => panic!("the newest screenshot is not last"),
    }
}

/// `ChatRequest` has no `PartialEq`; this compares two request lists the
/// way the prefix assertions do, part for part.
fn assert_requests_eq(left: &[ChatRequest], right: &[ChatRequest]) {
    assert_eq!(left.len(), right.len());
    for (left, right) in left.iter().zip(right) {
        assert_eq!(left.schema, right.schema);
        assert_eq!(left.effort, right.effort);
        assert_eq!(left.max_tokens, right.max_tokens);
        assert_eq!(left.turns.len(), right.turns.len());
        for (lt, rt) in left.turns.iter().zip(&right.turns) {
            assert_eq!(lt.role, rt.role);
            assert_eq!(lt.parts.len(), rt.parts.len());
            for (lp, rp) in lt.parts.iter().zip(&rt.parts) {
                match (lp, rp) {
                    (ChatPart::Text(a), ChatPart::Text(b)) => assert_eq!(a, b),
                    (ChatPart::Image(a), ChatPart::Image(b)) => assert!(Arc::ptr_eq(a, b)),
                    _ => panic!("message part changed kind"),
                }
            }
        }
    }
}

fn escalation_reasons(events: &[TraceEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

fn planner_ticks(events: &[TraceEvent]) -> Vec<u32> {
    events
        .iter()
        .filter_map(|event| match event {
            TraceEvent::PlannerRequest { tick, .. } | TraceEvent::PlannerResponse { tick, .. } => {
                Some(*tick)
            }
            _ => None,
        })
        .collect()
}

/// A scripted model whose answers can fail: the extra call must survive a
/// failed answer without failing the run.
#[derive(Debug)]
struct ScriptedModel {
    responses: Mutex<VecDeque<Result<ChatResponse, ModelError>>>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl ScriptedModel {
    fn new(responses: Vec<Result<ChatResponse, ModelError>>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl ChatModel for ScriptedModel {
    fn name(&self) -> &str {
        "scripted"
    }

    async fn complete(&self, request: ChatRequest) -> Result<ChatResponse, ModelError> {
        self.requests.lock().unwrap().push(request);
        match self.responses.lock().unwrap().pop_front() {
            Some(result) => result,
            None => Err(ModelError::BadResponse("no scripted answer".into())),
        }
    }
}

#[tokio::test]
async fn a_second_done_ends_the_run_and_is_traced() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        done_answer("saved the first one"),
        done_answer("every part is done"),
    ]));
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_check_done(true);
    let ledger = Ledger::new();
    let frame = frame(1);
    let recorder = FakeRecorder::default();

    let step = policy
        .next_step(context(PARTS_GOAL, &ledger, &frame, 0), &recorder)
        .await
        .unwrap();
    // The second answer counts: the run ends on it, not on the first.
    assert_eq!(
        step,
        Step::Done {
            message: "every part is done".into()
        }
    );

    let requests = model.requests();
    assert_eq!(requests.len(), 2);
    // The extra call holds the first request as a prefix, adds the
    // planner's own answer and the one question, and sends no new picture.
    assert_prefix(&requests[0], &requests[1]);
    assert_eq!(image_count(&requests[1]), 1);
    assert_eq!(requests[1].schema, requests[0].schema);
    assert_eq!(requests[1].effort, requests[0].effort);
    let first = requests[0].turns.len();
    assert_eq!(requests[1].turns[first].role, ChatRole::Assistant);
    assert_eq!(
        turn_text(&requests[1].turns[first]),
        done_answer("saved the first one").to_string()
    );
    assert_eq!(requests[1].turns[first + 1].role, ChatRole::User);
    assert_eq!(turn_text(&requests[1].turns[first + 1]), CHECK_MESSAGE);

    // One escalation for the check, and the extra call is traced like any
    // other planner call, on the same tick: main request, main response,
    // check request, check response.
    assert_eq!(
        escalation_reasons(&recorder.events()),
        vec!["done_checked (confirmed)".to_owned()]
    );
    assert_eq!(planner_ticks(&recorder.events()), vec![0; 4]);
    assert!(core_engine::check_done::is_done_checked_reason(
        "done_checked (confirmed)"
    ));
    assert!(!core_engine::check_done::is_done_checked_reason(
        "refused_repeat"
    ));
}

#[tokio::test]
async fn a_second_step_carries_on_and_keeps_every_turn_as_a_prefix() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        done_answer("saved the first one"),
        click_answer("save button"),
        wait_answer("after"),
    ]));
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_check_done(true);
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..3).map(frame).collect();
    let recorder = FakeRecorder::default();

    // The second answer is another step: it carries on as usual.
    let step = policy
        .next_step(context(PARTS_GOAL, &ledger, &frames[0], 0), &recorder)
        .await
        .unwrap();
    assert_eq!(step, click("save button"));
    ledger.push("fact 1");
    let step = policy
        .next_step(context(PARTS_GOAL, &ledger, &frames[1], 1), &recorder)
        .await
        .unwrap();
    assert_eq!(
        step,
        Step::Act {
            action: Action::Wait { ms: 1000 },
            target: "after".into(),
            note: Some("after".into()),
            risk: false,
            why_risky: String::new(),
        }
    );

    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    // The check request keeps the first request as a prefix ...
    assert_prefix(&requests[0], &requests[1]);
    // ... and the next normal request still holds all earlier turns,
    // including both extra messages and the second answer, as an exact
    // prefix.
    assert_prefix(&requests[0], &requests[2]);
    assert_prefix(&requests[1], &requests[2]);
    let turns = &requests[2].turns;
    let first = requests[0].turns.len();
    assert_eq!(turns[first].role, ChatRole::Assistant);
    assert_eq!(turn_text(&turns[first + 1]), CHECK_MESSAGE);
    assert_eq!(turns[first + 2].role, ChatRole::Assistant);
    // The newest picture is still the last one: the check added none.
    assert_eq!(image_count(&requests[2]), 2);
    assert_newest_image(&requests[2], &frames[1]);

    assert_eq!(
        escalation_reasons(&recorder.events()),
        vec!["done_checked (went on)".to_owned()]
    );
    assert!(core_engine::check_done::is_done_checked_reason(
        "done_checked (went on)"
    ));
}

#[tokio::test]
async fn a_goal_with_one_part_makes_no_extra_call() {
    let model = Arc::new(FakeChatModel::from_json(vec![done_answer("saved")]));
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_check_done(true);
    let ledger = Ledger::new();
    let frame = frame(1);
    let recorder = FakeRecorder::default();

    let step = policy
        .next_step(context(ONE_PART_GOAL, &ledger, &frame, 0), &recorder)
        .await
        .unwrap();
    assert_eq!(
        step,
        Step::Done {
            message: "saved".into()
        }
    );
    assert_eq!(model.requests().len(), 1);
    assert!(escalation_reasons(&recorder.events()).is_empty());
}

#[tokio::test]
async fn at_most_two_checks_happen_per_run() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        done_answer("one"),
        click_answer("save"),
        done_answer("two"),
        done_answer("three"),
        done_answer("four"),
    ]));
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_check_done(true);
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..3).map(frame).collect();
    let recorder = FakeRecorder::default();

    // Check 1: the second answer carries on.
    let step = policy
        .next_step(context(PARTS_GOAL, &ledger, &frames[0], 0), &recorder)
        .await
        .unwrap();
    assert_eq!(step, click("save"));
    ledger.push("fact 1");
    // Check 2: the second answer is done again, and the run ends on it.
    let step = policy
        .next_step(context(PARTS_GOAL, &ledger, &frames[1], 1), &recorder)
        .await
        .unwrap();
    assert_eq!(
        step,
        Step::Done {
            message: "three".into()
        }
    );
    // The budget is used up: a later done ends the run as it is, with no
    // extra call.
    let step = policy
        .next_step(context(PARTS_GOAL, &ledger, &frames[2], 2), &recorder)
        .await
        .unwrap();
    assert_eq!(
        step,
        Step::Done {
            message: "four".into()
        }
    );

    // Two main calls with a check each, one plain call after them.
    assert_eq!(model.requests().len(), 5);
    assert_eq!(
        escalation_reasons(&recorder.events()),
        vec![
            "done_checked (went on)".to_owned(),
            "done_checked (confirmed)".to_owned()
        ]
    );
}

#[tokio::test]
async fn a_failed_extra_call_leaves_the_first_done_standing() {
    let model = ScriptedModel::new(vec![
        Ok(json_response(done_answer("saved the first one"))),
        Err(ModelError::Transport("the check call failed".into())),
    ]);
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_check_done(true);
    let ledger = Ledger::new();
    let frame = frame(1);
    let recorder = FakeRecorder::default();

    // The check must not fail the run: the first done stands.
    let step = policy
        .next_step(context(PARTS_GOAL, &ledger, &frame, 0), &recorder)
        .await
        .unwrap();
    assert_eq!(
        step,
        Step::Done {
            message: "saved the first one".into()
        }
    );
    assert_eq!(model.requests().len(), 2);
    assert_eq!(
        escalation_reasons(&recorder.events()),
        vec!["done_checked (no answer)".to_owned()]
    );
    assert!(core_engine::check_done::is_done_checked_reason(
        "done_checked (no answer)"
    ));
}

#[tokio::test]
async fn an_unreadable_extra_answer_leaves_the_first_done_standing() {
    let unreadable = ChatResponse {
        text: "I cannot go through the goal right now".into(),
        json: None,
        usage: Default::default(),
        latency: Default::default(),
    };
    let model = Arc::new(FakeChatModel::new(vec![
        json_response(done_answer("saved the first one")),
        unreadable,
    ]));
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_check_done(true);
    let ledger = Ledger::new();
    let frame = frame(1);
    let recorder = FakeRecorder::default();

    let step = policy
        .next_step(context(PARTS_GOAL, &ledger, &frame, 0), &recorder)
        .await
        .unwrap();
    assert_eq!(
        step,
        Step::Done {
            message: "saved the first one".into()
        }
    );
    // The unreadable answer was still received, so it is traced like any
    // other response; only the step stays the first done.
    assert_eq!(model.requests().len(), 2);
    assert_eq!(
        escalation_reasons(&recorder.events()),
        vec!["done_checked (no answer)".to_owned()]
    );
    let responses = recorder
        .events()
        .iter()
        .filter(|event| matches!(event, TraceEvent::PlannerResponse { .. }))
        .count();
    assert_eq!(responses, 2);
}

#[tokio::test]
async fn with_the_option_off_a_done_ends_the_run_without_a_check() {
    // The option off is the policy as it was before: one call, one answer,
    // and a default-built policy and an explicitly off one agree on every
    // request and every trace event.
    let script = vec![done_answer("saved the first one")];
    let default_model = Arc::new(FakeChatModel::from_json(script.clone()));
    let mut default_policy = GrowingPolicy::new(default_model.clone(), 8);
    let off_model = Arc::new(FakeChatModel::from_json(script));
    let mut off_policy = GrowingPolicy::new(off_model.clone(), 8).with_check_done(false);
    let ledger = Ledger::new();
    let frame = frame(1);
    let default_recorder = FakeRecorder::default();
    let off_recorder = FakeRecorder::default();

    let default_step = default_policy
        .next_step(context(PARTS_GOAL, &ledger, &frame, 0), &default_recorder)
        .await
        .unwrap();
    let off_step = off_policy
        .next_step(context(PARTS_GOAL, &ledger, &frame, 0), &off_recorder)
        .await
        .unwrap();
    assert_eq!(
        default_step,
        Step::Done {
            message: "saved the first one".into()
        }
    );
    assert_eq!(off_step, default_step);
    assert_requests_eq(&off_model.requests(), &default_model.requests());
    let prompts = |events: &[TraceEvent]| {
        events
            .iter()
            .filter_map(|event| match event {
                TraceEvent::PlannerRequest { prompt, .. } => Some(prompt.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        prompts(&off_recorder.events()),
        prompts(&default_recorder.events())
    );
    assert!(escalation_reasons(&off_recorder.events()).is_empty());
}

#[tokio::test]
async fn the_image_limit_still_holds_with_the_check() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        done_answer("one"),
        click_answer("save"),
        wait_answer("hold"),
        done_answer("two"),
        done_answer("three"),
    ]));
    // Two pictures is the limit: the check adds none, and the third turn
    // still starts a fresh request, where the second check runs.
    let mut policy = GrowingPolicy::new(model.clone(), 2).with_check_done(true);
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..3).map(frame).collect();
    let recorder = FakeRecorder::default();

    // Check 1 on the fresh first request; the second answer carries on.
    let step = policy
        .next_step(context(PARTS_GOAL, &ledger, &frames[0], 0), &recorder)
        .await
        .unwrap();
    assert_eq!(step, click("save"));
    ledger.push("fact 1");
    // A wait answer: no check, the conversation grows to two pictures.
    let step = policy
        .next_step(context(PARTS_GOAL, &ledger, &frames[1], 1), &recorder)
        .await
        .unwrap();
    assert_eq!(step, wait_step("hold"));
    ledger.push("fact 2");
    // The limit forces a fresh request; check 2 runs on it and the run
    // ends on the second done.
    let step = policy
        .next_step(context(PARTS_GOAL, &ledger, &frames[2], 2), &recorder)
        .await
        .unwrap();
    assert_eq!(
        step,
        Step::Done {
            message: "three".into()
        }
    );

    // Main, check, main, fresh main, check: the picture counts stay within
    // the limit, and the check never adds a picture of its own.
    let requests = model.requests();
    assert_eq!(requests.len(), 5);
    let images: Vec<usize> = requests.iter().map(image_count).collect();
    assert_eq!(images, vec![1, 1, 2, 1, 1]);
    assert_newest_image(&requests[0], &frames[0]);
    assert_newest_image(&requests[2], &frames[1]);
    assert_newest_image(&requests[3], &frames[2]);
    assert_eq!(
        escalation_reasons(&recorder.events()),
        vec![
            "done_checked (went on)".to_owned(),
            "done_checked (confirmed)".to_owned()
        ]
    );
}

/// The wait step of `wait_answer`, for the image-limit test.
fn wait_step(label: &str) -> Step {
    Step::Act {
        action: Action::Wait { ms: 1000 },
        target: label.into(),
        note: Some(label.into()),
        risk: false,
        why_risky: String::new(),
    }
}

// The `has_parts` rules, checked straight against the policy's own function.

#[test]
fn the_check_message_is_the_required_text_word_for_word() {
    // The test file holds its own copy of the text, so a wording change in
    // the policy fails here too.
    assert_eq!(core_engine::check_done::CHECK_DONE_MESSAGE, CHECK_MESSAGE);
}

#[test]
fn every_word_class_marks_a_goal_with_parts() {
    // A comma or a semicolon joins parts.
    assert!(has_parts("save the story, then send it", false));
    assert!(has_parts("save the story; send it", false));
    // The connector words and the number words, as whole words.
    for word in ["and", "then", "also", "both", "all", "each", "every"] {
        assert!(
            has_parts(&format!("save the story {word} it"), false),
            "{word}"
        );
    }
    for word in [
        "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ] {
        assert!(
            has_parts(&format!("read the {word} stories"), false),
            "{word}"
        );
    }
    // The match ignores case.
    assert!(has_parts("Save the story AND send it", false));
}

#[test]
fn a_correction_always_marks_parts() {
    // A correction is a later part, whatever the first goal said.
    assert!(has_parts("save the story", true));
}

#[test]
fn one_part_goals_have_no_parts() {
    assert!(!has_parts("save the story", false));
    assert!(!has_parts("Save the daily report", false));
    // Whole words only: "and" inside another word does not count.
    assert!(!has_parts("read the candy jar", false));
    assert!(!has_parts("stand by the door", false));
    // "almost" is not "all"; "everything" is not "every".
    assert!(!has_parts("write almost everything", false));
    // Digits do not count as number words, and "one" is below them.
    assert!(!has_parts("read the 2 stories", false));
    assert!(!has_parts("save 10 stories", false));
    assert!(!has_parts("save the one story", false));
    // An empty goal holds no parts.
    assert!(!has_parts("", false));
}

#[test]
fn quoted_text_does_not_count() {
    for goal in [
        "open \"Read, save\" now",
        "open “Read, save” now",
        "play 'Rock and Roll'",
        "play ‘Rock and Roll’ now",
        "\"All or nothing\" is the song to play",
    ] {
        assert!(!has_parts(goal, false), "{goal}");
    }
    // Words after a closed quote still count, whatever kind of quote it was.
    for goal in [
        "open \"Inbox\" and archive it",
        "open “Inbox” and archive it",
        "play ‘Dry Season’, then like it",
        "play 'Dry Season' then like it",
    ] {
        assert!(has_parts(goal, false), "{goal}");
    }
    // An apostrophe inside a word opens nothing.
    assert!(has_parts("read Priya's mail and Sam's mail", false));
    // A quote that never closes is plain text: better to ask once too often.
    assert!(has_parts("open \"Inbox and archive it", false));
}

/// The policy's own `has_parts`, so the tests above read as one rule.
fn has_parts(goal: &str, corrected: bool) -> bool {
    core_engine::check_done::has_parts(goal, corrected)
}
