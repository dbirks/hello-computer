// Test assertions intentionally unwrap fake model responses and JSON schema data.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use agent_types::{Action, ChatPart, Effort, KeyCombo, MouseButton, NormPoint, WindowInfo};
use common::*;
use core_engine::policy::{LastAction, action_phrase, last_action_line};
use core_engine::{DirectPolicy, Ledger, Policy, Step, StepContext};
use serde_json::{Value, json};

fn answer(action: &str, text: &str) -> Value {
    // No amount field on purpose: answers without one must fall back to five.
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

fn answer_with_amount(action: &str, text: &str, amount: Value) -> Value {
    let mut value = answer(action, text);
    value["amount"] = amount;
    value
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
        loop_note: None,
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
            action: Action::Fill {
                at,
                text: "hello".into(),
                replace: false,
                submit: false,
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
    assert_eq!(schema["required"].as_array().unwrap().len(), 11);
    assert_eq!(schema["properties"]["amount"]["type"], "integer");
    assert_eq!(schema["properties"]["replace"]["type"], "boolean");
    assert_eq!(schema["properties"]["submit"]["type"], "boolean");
}

#[tokio::test]
async fn scroll_amount_is_chosen_by_the_model_and_defaults_to_five() {
    let at = NormPoint::from_thousandths(250.0, 750.0);
    let cases: Vec<(Value, i32)> = vec![
        (json!(1), 1),
        (json!(2), 2),
        (json!(15), 15),
        // Out of range and missing both mean the old fixed five.
        (json!(0), 5),
        (json!(16), 5),
        (json!(-1), 5),
        (Value::Null, 5),
    ];
    for (amount, expected) in cases {
        let mut values = vec![
            answer_with_amount("scroll_down", "", amount.clone()),
            answer_with_amount("scroll_up", "", amount),
        ];
        // A missing amount must parse as well: drop the field entirely.
        let mut missing = answer_with_amount("scroll_down", "", Value::Null);
        missing.as_object_mut().unwrap().remove("amount");
        values.push(missing);
        let model = Arc::new(FakeChatModel::from_json(values));
        let mut policy = DirectPolicy::new(model);
        let recorder = FakeRecorder::default();
        let ledger = Ledger::new();
        let frame = frame(0);
        let window = WindowInfo {
            title: "Window".into(),
            class: "test".into(),
        };
        let down = policy
            .next_step(context(&ledger, &frame, &window), &recorder)
            .await
            .unwrap();
        let up = policy
            .next_step(context(&ledger, &frame, &window), &recorder)
            .await
            .unwrap();
        let absent = policy
            .next_step(context(&ledger, &frame, &window), &recorder)
            .await
            .unwrap();
        for (step, direction) in [(down, expected), (up, -expected), (absent, 5)] {
            assert_eq!(
                step,
                Step::Act {
                    action: Action::Scroll {
                        at,
                        dx: 0,
                        dy: direction
                    },
                    target: "target".into(),
                    note: Some("new fact".into()),
                    risk: false,
                }
            );
        }
    }
}

#[tokio::test]
async fn amount_is_ignored_for_other_actions() {
    let model = Arc::new(FakeChatModel::from_json(vec![answer_with_amount(
        "click",
        "",
        json!(3),
    )]));
    let mut policy = DirectPolicy::new(model);
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = WindowInfo {
        title: "Window".into(),
        class: "test".into(),
    };
    let step = policy
        .next_step(context(&ledger, &frame, &window), &recorder)
        .await
        .unwrap();
    assert_eq!(
        step,
        Step::Act {
            action: Action::Click {
                at: NormPoint::from_thousandths(250.0, 750.0),
                button: MouseButton::Left,
                count: 1,
            },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
        }
    );
}

#[test]
fn the_ledger_line_names_the_real_amount() {
    // The engine writes "Did: {action_phrase}" and both policies show the
    // same phrase as the "Last action" line, so a chosen amount must appear
    // there verbatim, not as the old fixed five.
    let at = NormPoint::new(0.5, 0.5);
    let down = Action::Scroll { at, dx: 0, dy: 2 };
    assert_eq!(
        action_phrase(&down, "State dropdown list"),
        "scrolled down 2 in \"State dropdown list\""
    );
    let up = Action::Scroll { at, dx: 0, dy: -12 };
    assert_eq!(
        last_action_line(Some(&LastAction::new(up, "State dropdown list", 0.4))),
        "Last action: scrolled up 12 in \"State dropdown list\". Screen changed: yes (0.400)."
    );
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
async fn the_loop_note_is_part_of_the_volatile_tail_only() {
    let note = "You have been on this exact screen 2 times before. From here you already tried: click \"Reply button\".";
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("done", "one"),
        answer("done", "two"),
    ]));
    let mut policy = DirectPolicy::new(model.clone());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = WindowInfo {
        title: "Window".into(),
        class: "test".into(),
    };
    // First call without a note, then one with it.
    policy
        .next_step(context(&ledger, &frame, &window), &recorder)
        .await
        .unwrap();
    let mut ctx = context(&ledger, &frame, &window);
    ctx.loop_note = Some(note);
    policy.next_step(ctx, &recorder).await.unwrap();

    let requests = model.requests();
    let plain_tail = text_b(&requests[0]);
    let noted_tail = text_b(&requests[1]);
    assert!(!plain_tail.contains("been on this exact screen"));
    assert!(noted_tail.contains(note));
    // The note is appended to the tail, so the prefix stays cacheable.
    assert!(noted_tail.starts_with(&format!("{plain_tail}\n{note}")));
    // System prompt and goal-and-ledger text do not change.
    assert_eq!(
        text_a(&requests[1]),
        text_a(&requests[0]),
        "the goal-and-ledger text changed"
    );
    match &requests[1].turns[0].parts[0] {
        ChatPart::Text(text) => assert_eq!(text, core_engine::direct::SYSTEM_PROMPT),
        ChatPart::Image(_) => panic!("the system turn was an image"),
    }
}

fn text_b(request: &agent_types::ChatRequest) -> String {
    match &request.turns[1].parts[1] {
        ChatPart::Text(text) => text.clone(),
        ChatPart::Image(_) => panic!("text B was an image"),
    }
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

fn fill_answer(text: &str, replace: Value, submit: Value) -> Value {
    json!({
        "seen": "The screen is unchanged.",
        "progress": "",
        "action": "type",
        "target": "Search field",
        "x": 250,
        "y": 750,
        "text": text,
        "replace": replace,
        "submit": submit,
        "risky": false
    })
}

#[tokio::test]
async fn type_answers_become_fills_with_the_flags_from_the_answer() {
    let at = NormPoint::from_thousandths(250.0, 750.0);
    let cases: Vec<(Value, Action)> = vec![
        (
            fill_answer("hello", json!(false), json!(false)),
            Action::Fill {
                at,
                text: "hello".into(),
                replace: false,
                submit: false,
            },
        ),
        (
            fill_answer("hello", json!(true), json!(false)),
            Action::Fill {
                at,
                text: "hello".into(),
                replace: true,
                submit: false,
            },
        ),
        (
            fill_answer("hello", json!(false), json!(true)),
            Action::Fill {
                at,
                text: "hello".into(),
                replace: false,
                submit: true,
            },
        ),
        (
            fill_answer("hello", json!(true), json!(true)),
            Action::Fill {
                at,
                text: "hello".into(),
                replace: true,
                submit: true,
            },
        ),
        // An empty text with replace clears the field.
        (
            fill_answer("", json!(true), json!(false)),
            Action::Fill {
                at,
                text: String::new(),
                replace: true,
                submit: false,
            },
        ),
    ];
    for (answer, expected) in cases {
        let model = Arc::new(FakeChatModel::from_json(vec![answer]));
        let mut policy = DirectPolicy::new(model);
        let recorder = FakeRecorder::default();
        let ledger = Ledger::new();
        let frame = frame(0);
        let window = WindowInfo {
            title: "Window".into(),
            class: "test".into(),
        };
        let step = policy
            .next_step(context(&ledger, &frame, &window), &recorder)
            .await
            .unwrap();
        assert_eq!(
            step,
            Step::Act {
                action: expected,
                target: "Search field".into(),
                note: None,
                risk: false,
            }
        );
    }
}

#[tokio::test]
async fn the_parser_accepts_answers_that_lack_the_fill_flags() {
    // Older answers have no replace or submit: both mean false, the old
    // behaviour, and the answer still parses.
    let at = NormPoint::from_thousandths(250.0, 750.0);
    let mut value = fill_answer("hello", json!(false), json!(false));
    value.as_object_mut().unwrap().remove("replace");
    value.as_object_mut().unwrap().remove("submit");
    let model = Arc::new(FakeChatModel::from_json(vec![value]));
    let mut policy = DirectPolicy::new(model);
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = WindowInfo {
        title: "Window".into(),
        class: "test".into(),
    };
    let step = policy
        .next_step(context(&ledger, &frame, &window), &recorder)
        .await
        .unwrap();
    assert_eq!(
        step,
        Step::Act {
            action: Action::Fill {
                at,
                text: "hello".into(),
                replace: false,
                submit: false,
            },
            target: "Search field".into(),
            note: None,
            risk: false,
        }
    );
}

#[tokio::test]
async fn empty_text_without_replace_is_still_a_bad_response() {
    let model = Arc::new(FakeChatModel::from_json(vec![fill_answer(
        "",
        json!(false),
        json!(false),
    )]));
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
