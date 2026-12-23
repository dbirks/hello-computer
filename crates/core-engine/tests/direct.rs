// Test assertions intentionally unwrap fake model responses and JSON schema data.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use agent_types::{Action, ChatPart, Effort, KeyCombo, MouseButton, NormPoint, WindowInfo};
use common::*;
use core_engine::{DirectPolicy, Ledger, Policy, Step, StepContext};
use serde_json::{Value, json};

fn answer(action: &str, text: &str) -> Value {
    json!({
        "seen": "The screen is unchanged.",
        "progress": "new fact",
        "action": action,
        "target": "target",
        "x": 250,
        "y": 750,
        "text": text,
        "risky": false
    })
}

fn context<'a>(
    ledger: &'a Ledger,
    frame: &'a agent_types::Frame,
    window: &'a WindowInfo,
) -> StepContext<'a> {
    StepContext {
        goal: "test goal",
        ledger,
        frame,
        window: Some(window),
        tick: 0,
        last: None,
        effort: Effort::Low,
    }
}

#[tokio::test]
async fn maps_every_action_and_builds_strict_request() {
    let values = vec![
        answer("click", ""),
        answer("double_click", ""),
        answer("right_click", ""),
        answer("hover", ""),
        answer("type", "hello"),
        answer("key", "ctrl+a"),
        answer("scroll_down", ""),
        answer("scroll_up", ""),
        answer("wait", ""),
        answer("done", "all done"),
        answer("ask_user", "Which one?"),
    ];
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = DirectPolicy::new(model.clone());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = WindowInfo {
        title: "Window".into(),
        class: "test".into(),
    };
    let at = NormPoint::from_thousandths(250.0, 750.0);
    let expected = vec![
        Step::Act {
            action: Action::Click {
                at,
                button: MouseButton::Left,
                count: 1,
            },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
        },
        Step::Act {
            action: Action::Click {
                at,
                button: MouseButton::Left,
                count: 2,
            },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
        },
        Step::Act {
            action: Action::Click {
                at,
                button: MouseButton::Right,
                count: 1,
            },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
        },
        Step::Act {
            action: Action::Hover { at },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
        },
        Step::Act {
            action: Action::Type {
                text: "hello".into(),
            },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
        },
        Step::Act {
            action: Action::Press {
                combo: "ctrl+a".parse::<KeyCombo>().unwrap(),
            },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
        },
        Step::Act {
            action: Action::Scroll { at, dx: 0, dy: 5 },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
        },
        Step::Act {
            action: Action::Scroll { at, dx: 0, dy: -5 },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
        },
        Step::Act {
            action: Action::Wait { ms: 1000 },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
        },
        Step::Done {
            message: "all done".into(),
        },
        Step::AskUser {
            question: "Which one?".into(),
        },
    ];
    for expected_step in expected {
        let actual = policy
            .next_step(context(&ledger, &frame, &window), &recorder)
            .await
            .unwrap();
        assert_eq!(actual, expected_step);
    }

    let requests = model.requests();
    assert_eq!(requests.len(), 11);
    let request = &requests[0];
    assert_eq!(request.max_tokens, 3000);
    assert_eq!(request.turns.len(), 2);
    assert_eq!(request.turns[1].parts.len(), 3);
    assert!(matches!(request.turns[1].parts[2], ChatPart::Image(_)));
    let (name, schema) = request.schema.as_ref().unwrap();
    assert_eq!(name, "next_action");
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["required"].as_array().unwrap().len(), 8);
}

#[tokio::test]
async fn text_a_is_prefix_stable_as_ledger_grows() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("done", "one"),
        answer("done", "two"),
    ]));
    let mut policy = DirectPolicy::new(model.clone());
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frame = frame(0);
    let window = WindowInfo {
        title: "Window".into(),
        class: "test".into(),
    };
    policy
        .next_step(context(&ledger, &frame, &window), &recorder)
        .await
        .unwrap();
    ledger.push("Did: click \"Compose button\". Screen changed.");
    policy
        .next_step(context(&ledger, &frame, &window), &recorder)
        .await
        .unwrap();
    let requests = model.requests();
    let first = text_a(&requests[0]);
    let second = text_a(&requests[1]);
    assert!(
        second.starts_with(&first),
        "{first:?} is not a prefix of {second:?}"
    );
}

#[tokio::test]
async fn malformed_key_and_empty_type_are_bad_responses() {
    for value in [answer("key", "not+a+key"), answer("type", "")] {
        let model = Arc::new(FakeChatModel::from_json(vec![value]));
        let mut policy = DirectPolicy::new(model);
        let recorder = FakeRecorder::default();
        let ledger = Ledger::new();
        let frame = frame(0);
        let window = WindowInfo {
            title: "Window".into(),
            class: "test".into(),
        };
        let result = policy
            .next_step(context(&ledger, &frame, &window), &recorder)
            .await;
        assert!(matches!(
            result,
            Err(agent_types::ModelError::BadResponse(_))
        ));
    }
}

#[tokio::test]
async fn summarize_is_plain_low_effort_and_limited() {
    let model = Arc::new(FakeChatModel::new(vec![agent_types::ChatResponse {
        text: "a short summary".into(),
        json: None,
        usage: Default::default(),
        latency: Default::default(),
    }]));
    let mut policy = DirectPolicy::new(model.clone());
    let summary = policy.summarize(&["fact one".into()]).await.unwrap();
    assert_eq!(summary, "a short summary");
    let requests = model.requests();
    assert!(requests[0].schema.is_none());
    assert_eq!(requests[0].effort, Effort::Low);
    let prompt = match &requests[0].turns[0].parts[0] {
        ChatPart::Text(text) => text,
        ChatPart::Image(_) => panic!("summary system turn was an image"),
    };
    assert!(prompt.contains("80 words"));
}
