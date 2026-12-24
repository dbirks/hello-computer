// Growing-policy tests use only the scripted fakes in `common`.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use agent_types::{ChatPart, ChatRequest, ChatResponse, ChatRole, Effort, Frame, ModelError};
use common::*;
use core_engine::{DirectPolicy, GrowingPolicy, Ledger, Policy, Step, StepContext};
use serde_json::{Value, json};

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

async fn next(
    policy: &mut GrowingPolicy,
    ledger: &Ledger,
    frame: &Frame,
    tick: u32,
) -> Result<Step, ModelError> {
    let recorder = FakeRecorder::default();
    policy
        .next_step(context(ledger, frame, tick), &recorder)
        .await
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

fn user_text(request: &ChatRequest) -> String {
    turn_text(request.turns.last().unwrap())
}

fn all_text(request: &ChatRequest) -> String {
    request
        .turns
        .iter()
        .map(turn_text)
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

#[tokio::test]
async fn five_turns_keep_the_whole_previous_request_as_a_prefix() {
    let values: Vec<Value> = (0..5).map(|n| answer(&format!("answer {n}"))).collect();
    let expected_answer = values[0].to_string();
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = GrowingPolicy::new(model.clone(), 8);
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..5).map(frame).collect();

    for tick in 0..5u32 {
        if tick > 0 {
            ledger.push(format!("fact {tick}"));
        }
        next(&mut policy, &ledger, &frames[tick as usize], tick)
            .await
            .unwrap();
    }

    let requests = model.requests();
    assert_eq!(requests.len(), 5);
    for pair in requests.windows(2) {
        assert_prefix(&pair[0], &pair[1]);
    }
    let second_user = user_text(&requests[1]);
    assert!(second_user.contains("fact 1"), "{second_user}");
    assert!(!second_user.contains("Goal:"), "{second_user}");
    assert!(!second_user.contains("fact 0"), "{second_user}");
    let assistant = &requests[1].turns[requests[0].turns.len()];
    assert_eq!(assistant.role, ChatRole::Assistant);
    assert_eq!(turn_text(assistant), expected_answer);
    assert_newest_image(&requests[4], &frames[4]);
}

#[tokio::test]
async fn trace_prompt_contains_earlier_answers_but_no_image_payloads() {
    let first = answer("trace-answer");
    let expected_answer = first.to_string();
    let model = Arc::new(FakeChatModel::from_json(vec![first, answer("second")]));
    let mut policy = GrowingPolicy::new(model, 8);
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let first_frame = frame(1);
    policy
        .next_step(context(&ledger, &first_frame, 0), &recorder)
        .await
        .unwrap();
    ledger.push("fact 1");
    let second_frame = frame(2);
    policy
        .next_step(context(&ledger, &second_frame, 1), &recorder)
        .await
        .unwrap();

    let prompts = recorder
        .events()
        .into_iter()
        .filter_map(|event| match event {
            agent_types::TraceEvent::PlannerRequest { prompt, .. } => Some(prompt),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[1].contains(&expected_answer), "{}", prompts[1]);
    assert!(prompts[1].contains("fact 1"), "{}", prompts[1]);
    assert!(!prompts[1].contains("data:image"));
}

#[tokio::test]
async fn the_image_limit_starts_a_fresh_direct_request() {
    let values: Vec<Value> = (0..3).map(|n| answer(&format!("answer {n}"))).collect();
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = GrowingPolicy::new(model.clone(), 2);
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..3).map(frame).collect();

    for tick in 0..3u32 {
        if tick > 0 {
            ledger.push(format!("fact {tick}"));
        }
        next(&mut policy, &ledger, &frames[tick as usize], tick)
            .await
            .unwrap();
    }

    let requests = model.requests();
    assert_eq!(image_count(&requests[0]), 1);
    assert_eq!(image_count(&requests[1]), 2);
    assert_eq!(image_count(&requests[2]), 1);
    assert_eq!(requests[2].turns.len(), 2);
    let fresh = user_text(&requests[2]);
    assert!(fresh.contains("Goal: test goal"), "{fresh}");
    assert!(
        fresh.contains("fact 1") && fresh.contains("fact 2"),
        "{fresh}"
    );
    assert!(!all_text(&requests[2]).contains("answer 0"));
    assert_newest_image(&requests[2], &frames[2]);
}

#[tokio::test]
async fn a_correction_restarts_with_the_restated_goal() {
    let values = vec![
        answer("old-answer-marker"),
        json!({"goal": "restated goal"}),
        answer("new-answer-marker"),
    ];
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = GrowingPolicy::new(model.clone(), 8);
    let mut ledger = Ledger::new();
    let first_frame = frame(1);
    next(&mut policy, &ledger, &first_frame, 0).await.unwrap();

    ledger.push("UserUpdate: use the other goal");
    let second_frame = frame(2);
    next(&mut policy, &ledger, &second_frame, 1).await.unwrap();

    let requests = model.requests();
    // The middle request is the text-only goal restatement.
    assert_eq!(requests.len(), 3);
    let fresh = &requests[2];
    assert_eq!(fresh.turns.len(), 2);
    let text = user_text(fresh);
    assert!(text.contains("Goal now: restated goal"), "{text}");
    assert!(text.contains("UserUpdate: use the other goal"), "{text}");
    assert!(text.contains("Goal: test goal"), "{text}");
    assert!(!all_text(fresh).contains("old-answer-marker"));
    assert_newest_image(fresh, &second_frame);
}

#[tokio::test]
async fn an_unparsable_answer_is_not_added_to_the_conversation() {
    let values = vec![
        answer("good-answer"),
        json!({"bad": "bad-answer-marker"}),
        answer("after-error"),
    ];
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = GrowingPolicy::new(model.clone(), 8);
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..3).map(frame).collect();

    next(&mut policy, &ledger, &frames[0], 0).await.unwrap();
    ledger.push("fact 1");
    assert!(next(&mut policy, &ledger, &frames[1], 1).await.is_err());
    ledger.push("fact 2");
    next(&mut policy, &ledger, &frames[2], 2).await.unwrap();

    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    // The failed turn contributed neither its user message nor its answer.
    assert_eq!(requests[2].turns.len(), 4);
    assert!(!all_text(&requests[2]).contains("bad-answer-marker"));
    assert_prefix(&requests[0], &requests[2]);
}

#[tokio::test]
async fn compaction_also_starts_a_fresh_request() {
    let summary = ChatResponse {
        text: "compact facts".into(),
        json: None,
        usage: Default::default(),
        latency: Default::default(),
    };
    let model = Arc::new(FakeChatModel::new(vec![
        json_response(answer("old-answer-marker")),
        summary,
        json_response(answer("after")),
    ]));
    let mut policy = GrowingPolicy::new(model.clone(), 8);
    let mut ledger = Ledger::new();
    ledger.push("old fact");
    let first_frame = frame(1);
    next(&mut policy, &ledger, &first_frame, 0).await.unwrap();

    let summary = policy.summarize(ledger.lines()).await.unwrap();
    ledger.compact(summary);
    let second_frame = frame(2);
    next(&mut policy, &ledger, &second_frame, 1).await.unwrap();

    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2].turns.len(), 2);
    let text = user_text(&requests[2]);
    assert!(text.contains("SUMMARY: compact facts"), "{text}");
    assert!(!all_text(&requests[2]).contains("old-answer-marker"));
}

#[tokio::test]
async fn parsing_and_schema_are_direct_policys() {
    let value = answer("parse-me");
    let response = ChatResponse {
        text: format!("answer wrapped in prose\n{value}\ntrailing prose"),
        json: None,
        usage: Default::default(),
        latency: Default::default(),
    };
    let direct_model = Arc::new(FakeChatModel::new(vec![response.clone()]));
    let growing_model = Arc::new(FakeChatModel::new(vec![response]));
    let mut direct = DirectPolicy::new(direct_model.clone());
    let mut growing = GrowingPolicy::new(growing_model.clone(), 8);
    let ledger = Ledger::new();
    let frame = frame(1);
    let recorder = FakeRecorder::default();

    let direct_step = direct
        .next_step(context(&ledger, &frame, 0), &recorder)
        .await
        .unwrap();
    let growing_step = growing
        .next_step(context(&ledger, &frame, 0), &recorder)
        .await
        .unwrap();
    assert_eq!(direct_step, growing_step);
    assert_eq!(direct.system_prompt(), growing.system_prompt());
    let direct_requests = direct_model.requests();
    let growing_requests = growing_model.requests();
    assert_eq!(direct_requests[0].schema, growing_requests[0].schema);
}
