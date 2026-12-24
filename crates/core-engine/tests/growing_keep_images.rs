// keep_images tests use only the scripted fakes in `common`.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, Answer, ChatPart, ChatRequest, ChatRole, Decider, DecisionResponse, Effort, Frame,
    ModelError, MouseButton, NormPoint, TraceEvent, Usage,
};
use async_trait::async_trait;
use common::*;
use core_engine::{GrowingPolicy, LastAction, Ledger, Policy, StepContext};
use serde_json::{Value, json};

/// The text that stands in place of a dropped picture; it must match the
/// marker the growing policy writes.
const MARKER: &str = "(screenshot removed)";

fn answer(label: &str) -> Value {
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

fn context<'a>(ledger: &'a Ledger, frame: &'a Frame, tick: u32) -> StepContext<'a> {
    StepContext {
        goal: "test goal",
        ledger,
        frame,
        window: None,
        tick,
        last: None,
        effort: Effort::Low,
        turn_limit: Some(20),
    }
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

fn marker_count(request: &ChatRequest) -> usize {
    request
        .turns
        .iter()
        .map(|turn| {
            turn.parts
                .iter()
                .filter(|part| matches!(part, ChatPart::Text(text) if text == MARKER))
                .count()
        })
        .sum()
}

fn all_text(request: &ChatRequest) -> String {
    request
        .turns
        .iter()
        .flat_map(|turn| turn.parts.iter())
        .filter_map(|part| match part {
            ChatPart::Text(text) => Some(text.as_str()),
            ChatPart::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The text of every assistant turn, in order: the answers the request
/// carries, images left out.
fn assistant_texts(request: &ChatRequest) -> Vec<String> {
    request
        .turns
        .iter()
        .filter(|turn| turn.role == ChatRole::Assistant)
        .map(|turn| {
            turn.parts
                .iter()
                .filter_map(|part| match part {
                    ChatPart::Text(text) => Some(text.as_str()),
                    ChatPart::Image(_) => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect()
}

fn escalations(events: &[TraceEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

/// Whether `before` is a prefix of `after`: the same turns part for part,
/// text equal and images the very same Arc. This is what the server's prefix
/// cache reuses.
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

/// Run `turns` turns of one goal, pushing a ledger fact before every turn
/// after the first, the way the engine feeds the policy.
async fn run_turns(
    policy: &mut GrowingPolicy,
    ledger: &mut Ledger,
    frames: &[Frame],
    recorder: &FakeRecorder,
) {
    for (tick, frame) in frames.iter().enumerate() {
        if tick > 0 {
            ledger.push(format!("fact {tick}"));
        }
        policy
            .next_step(context(ledger, frame, tick as u32), recorder)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn off_keeps_the_picture_limit_restarting_afresh_over_ten_turns() {
    // The default, keep_images 0: the picture limit still starts the
    // conversation afresh, exactly as before this option existed.
    let values: Vec<Value> = (0..10).map(|n| answer(&format!("answer {n}"))).collect();
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = GrowingPolicy::new(model.clone(), 4);
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..10).map(frame).collect();
    let recorder = FakeRecorder::default();
    run_turns(&mut policy, &mut ledger, &frames, &recorder).await;

    let requests = model.requests();
    assert_eq!(requests.len(), 10);
    let counts: Vec<usize> = requests.iter().map(image_count).collect();
    assert_eq!(counts, vec![1, 2, 3, 4, 1, 2, 3, 4, 1, 2]);
    // The restart turns are fresh requests: the earlier answers are gone.
    assert_eq!(requests[4].turns.len(), 2);
    assert!(!all_text(&requests[4]).contains("answer 0"));
    assert!(!all_text(&requests[8]).contains("answer 4"));
    // And no picture was ever dropped, so no marker and no record.
    assert!(requests.iter().all(|request| marker_count(request) == 0));
    assert!(escalations(&recorder.events()).is_empty());
}

#[tokio::test]
async fn keep_one_drops_pictures_but_keeps_every_answer_over_ten_turns() {
    // max 4, keep 1: the picture counts follow the same shape as the off
    // case, but the conversation is kept and only the pictures go.
    let values: Vec<Value> = (0..10).map(|n| answer(&format!("answer {n}"))).collect();
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = GrowingPolicy::new(model.clone(), 4).with_keep_images(1);
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..10).map(frame).collect();
    let recorder = FakeRecorder::default();
    run_turns(&mut policy, &mut ledger, &frames, &recorder).await;

    let requests = model.requests();
    assert_eq!(requests.len(), 10);
    let counts: Vec<usize> = requests.iter().map(image_count).collect();
    assert_eq!(counts, vec![1, 2, 3, 4, 1, 2, 3, 4, 1, 2]);

    // Every answer up to the last request is still there, in order. Answer
    // 9 belongs to the last request itself, so it is not inside any request.
    let final_request = &requests[9];
    let answers = assistant_texts(final_request);
    assert_eq!(answers.len(), 9);
    for (index, text) in answers.iter().enumerate() {
        assert!(
            text.contains(&format!("answer {index}")),
            "answer {index} missing: {text}"
        );
    }
    // The goal and the ledger facts are kept too.
    assert!(all_text(final_request).contains("test goal"));
    assert!(all_text(final_request).contains("fact 8"));

    // The markers stand exactly where pictures were removed: two removals
    // of four pictures each.
    assert_eq!(marker_count(final_request), 8);
    assert_eq!(
        escalations(&recorder.events()),
        vec!["pictures_removed (4)", "pictures_removed (4)"]
    );

    // The request after a removal and the next one share the whole earlier
    // conversation as a prefix, and so do the plain continuation turns.
    assert_prefix(&requests[0], &requests[1]);
    assert_prefix(&requests[1], &requests[2]);
    assert_prefix(&requests[2], &requests[3]);
    assert_prefix(&requests[4], &requests[5]);
    assert_prefix(&requests[5], &requests[6]);
    assert_prefix(&requests[6], &requests[7]);
    assert_prefix(&requests[8], &requests[9]);
}

#[tokio::test]
async fn max_one_keep_one_removes_the_old_picture_every_turn() {
    // max 1 with keep 1: every turn removes the one old picture. The clamp
    // keeps keep_images at one picture, and the drop keeps none of them.
    let values: Vec<Value> = (0..3).map(|n| answer(&format!("answer {n}"))).collect();
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = GrowingPolicy::new(model.clone(), 1).with_keep_images(1);
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..3).map(frame).collect();
    let recorder = FakeRecorder::default();
    run_turns(&mut policy, &mut ledger, &frames, &recorder).await;

    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    let counts: Vec<usize> = requests.iter().map(image_count).collect();
    assert_eq!(counts, vec![1, 1, 1]);
    // The last request keeps the two earlier answers and marks the two
    // pictures that were removed.
    let answers = assistant_texts(&requests[2]);
    assert_eq!(answers.len(), 2);
    assert!(answers[0].contains("answer 0"));
    assert!(answers[1].contains("answer 1"));
    assert_eq!(marker_count(&requests[2]), 2);
    assert_eq!(
        escalations(&recorder.events()),
        vec!["pictures_removed (1)", "pictures_removed (1)"]
    );
}
#[tokio::test]
async fn keep_larger_than_max_is_clamped_to_the_same_behaviour() {
    // keep_images 10 with max 4 cannot stand: it is clamped to max - 1 = 3.
    // The clamped policy must behave exactly like keep_images 3 directly.
    let frames: Vec<Frame> = (0..7).map(frame).collect();
    let mut ledger = Ledger::new();
    let answers: Vec<Value> = (0..7).map(|n| answer(&format!("answer {n}"))).collect();

    let clamped_model = Arc::new(FakeChatModel::from_json(answers.clone()));
    let mut clamped = GrowingPolicy::new(clamped_model.clone(), 4).with_keep_images(10);
    let direct_model = Arc::new(FakeChatModel::from_json(answers));
    let mut direct = GrowingPolicy::new(direct_model.clone(), 4).with_keep_images(3);

    for (tick, frame) in frames.iter().enumerate() {
        if tick > 0 {
            ledger.push(format!("fact {tick}"));
        }
        clamped
            .next_step(
                context(&ledger, frame, tick as u32),
                &FakeRecorder::default(),
            )
            .await
            .unwrap();
        direct
            .next_step(
                context(&ledger, frame, tick as u32),
                &FakeRecorder::default(),
            )
            .await
            .unwrap();
    }

    let clamped_requests = clamped_model.requests();
    let direct_requests = direct_model.requests();
    assert_eq!(clamped_requests.len(), direct_requests.len());
    for (clamped, direct) in clamped_requests.iter().zip(&direct_requests) {
        assert_eq!(image_count(clamped), image_count(direct));
        assert_eq!(all_text(clamped), all_text(direct));
    }
    // The clamped policy never exceeds the picture limit it protects.
    assert!(
        clamped_requests
            .iter()
            .all(|request| image_count(request) <= 4)
    );
}

#[tokio::test]
async fn a_correction_still_starts_afresh_with_keep_images_on() {
    // A corrected goal is a reason to start afresh, even with the picture
    // dropping on: the restated goal replaces the conversation, and no
    // picture is dropped to get there.
    let values = vec![
        answer("old-answer-marker"),
        json!({"goal": "restated goal"}),
        answer("new-answer-marker"),
    ];
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_keep_images(1);
    let mut ledger = Ledger::new();
    let first_frame = frame(1);
    policy
        .next_step(context(&ledger, &first_frame, 0), &FakeRecorder::default())
        .await
        .unwrap();

    ledger.push("UserUpdate: use the other goal");
    let second_frame = frame(2);
    policy
        .next_step(context(&ledger, &second_frame, 1), &FakeRecorder::default())
        .await
        .unwrap();

    let requests = model.requests();
    // The middle request is the text-only goal restatement.
    assert_eq!(requests.len(), 3);
    let fresh = &requests[2];
    assert_eq!(fresh.turns.len(), 2);
    let text = all_text(fresh);
    assert!(text.contains("Goal now: restated goal"), "{text}");
    assert!(text.contains("UserUpdate: use the other goal"), "{text}");
    assert!(text.contains("Goal: test goal"), "{text}");
    // The old answer is gone and no picture was dropped.
    assert!(!text.contains("old-answer-marker"));
    assert_eq!(marker_count(fresh), 0);
}

/// A decision model that answers the aim check, for the aim test below.
struct FakeDecider {
    responses: Mutex<VecDeque<Result<DecisionResponse, ModelError>>>,
}

impl FakeDecider {
    fn new(results: Vec<Result<DecisionResponse, ModelError>>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(results.into_iter().collect()),
        })
    }
}

#[async_trait]
impl Decider for FakeDecider {
    fn name(&self) -> &str {
        "fake-decider"
    }

    async fn decide(
        &self,
        _request: agent_types::DecisionRequest,
    ) -> Result<DecisionResponse, ModelError> {
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::BadResponse("no scripted answer".into())))
    }
}

/// A decision answer that says the target is visible and well located at
/// the given point, above the aim thresholds.
fn located(x: f64, y: f64) -> DecisionResponse {
    let mut answers = BTreeMap::new();
    answers.insert("visible".into(), Answer::YesNo { probability: 0.95 });
    answers.insert(
        "where".into(),
        Answer::Locate {
            point: NormPoint::new(x, y),
            bbox: None,
            confidence: 0.9,
        },
    );
    DecisionResponse {
        answers,
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

fn click_action(at: NormPoint) -> Action {
    Action::Click {
        at,
        button: MouseButton::Left,
        count: 1,
    }
}

/// One planner click on a named target, the shape the aim check refines.
fn click_answer() -> Value {
    json!({
        "seen": "The screen is unchanged.",
        "progress": "",
        "action": "click",
        "target": "Send button (1000, 555)",
        "x": 800,
        "y": 550,
        "text": "",
        "replace": false,
        "submit": false,
        "risky": false
    })
}

#[tokio::test]
async fn the_senior_still_takes_its_turn_with_keep_images_on() {
    // The senior is configured and the last action left the screen
    // unchanged, so the senior takes the turn. The picture dropping runs
    // too: max 1 with keep 1 removes the old picture every turn.
    let planner = Arc::new(FakeChatModel::from_json(vec![answer("planner-answer")]));
    let senior = Arc::new(FakeChatModel::from_json(vec![answer("senior-answer")]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn agent_types::ChatModel>, 1)
        .with_keep_images(1)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn agent_types::ChatModel>));
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();

    // Turn 0: no last action, the planner drives.
    let first = frame(0);
    policy
        .next_step(context(&ledger, &first, 0), &recorder)
        .await
        .unwrap();

    // Turn 1: the last action left the screen unchanged, the senior drives.
    let second = frame(1);
    let last = LastAction::new(click_action(NormPoint::new(0.5, 0.5)), "button", 0.0);
    let ctx = StepContext {
        goal: "test goal",
        ledger: &ledger,
        frame: &second,
        window: None,
        tick: 1,
        last: Some(&last),
        effort: Effort::Low,
        turn_limit: Some(20),
    };
    policy.next_step(ctx, &recorder).await.unwrap();

    // The planner answered turn 0 only; the senior took turn 1.
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(senior.requests().len(), 1);
    // The picture was dropped and the senior took its turn.
    let reasons = escalations(&recorder.events());
    assert!(
        reasons.contains(&"senior (unchanged)".to_owned()),
        "{reasons:?}"
    );
    assert!(
        reasons.contains(&"pictures_removed (1)".to_owned()),
        "{reasons:?}"
    );
}

#[tokio::test]
async fn the_aim_still_refines_with_keep_images_on() {
    // The aim check is on and the picture dropping runs too. max 1 with
    // keep 1 removes the old picture every turn; the aim still moves the
    // point of the click.
    let decider = FakeDecider::new(vec![Ok(located(0.82, 0.57)), Ok(located(0.82, 0.57))]);
    let planner = Arc::new(FakeChatModel::from_json(vec![
        click_answer(),
        click_answer(),
    ]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn agent_types::ChatModel>, 1)
        .with_keep_images(1)
        .with_valen_aim(Some(Arc::clone(&decider) as Arc<dyn Decider>), true);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();

    let first = frame(0);
    policy
        .next_step(context(&ledger, &first, 0), &recorder)
        .await
        .unwrap();
    let second = frame(1);
    policy
        .next_step(context(&ledger, &second, 1), &recorder)
        .await
        .unwrap();

    // The aim moved the point on both turns, and the picture was dropped on
    // the second. The two differences are 20 and 20 thousandths, so the
    // move is 28.
    assert_eq!(
        escalations(&recorder.events()),
        vec!["aim_moved (28)", "pictures_removed (1)", "aim_moved (28)"]
    );
}
