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
            why_risky: String::new(),
            left: String::new(),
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
            why_risky: String::new(),
            left: String::new(),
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
            why_risky: String::new(),
            left: String::new(),
        },
        Step::Act {
            action: Action::Hover { at },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
            why_risky: String::new(),
            left: String::new(),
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
            why_risky: String::new(),
            left: String::new(),
        },
        Step::Act {
            action: Action::Press {
                combo: "ctrl+a".parse::<KeyCombo>().unwrap(),
            },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
            why_risky: String::new(),
            left: String::new(),
        },
        Step::Act {
            action: Action::Scroll { at, dx: 0, dy: 5 },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
            why_risky: String::new(),
            left: String::new(),
        },
        Step::Act {
            action: Action::Scroll { at, dx: 0, dy: -5 },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
            why_risky: String::new(),
            left: String::new(),
        },
        Step::Act {
            action: Action::Wait { ms: 1000 },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
            why_risky: String::new(),
            left: String::new(),
        },
        Step::Done {
            message: "all done".into(),
            left: String::new(),
        },
        Step::AskUser {
            question: "Which one?".into(),
            left: String::new(),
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
    assert_eq!(schema["required"].as_array().unwrap().len(), 13);
    assert!(
        schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("why_risky"))
    );
    assert_eq!(schema["properties"]["amount"]["type"], "integer");
    assert_eq!(schema["properties"]["replace"]["type"], "boolean");
    assert_eq!(schema["properties"]["submit"]["type"], "boolean");
}

/// serde_json keeps object keys in the order they are written, which is
/// what experiment 12 relies on: the schema reaches the server with its
/// properties in written order, so the model fills the answer's fields in
/// that order. Without the preserve_order feature this round trip would
/// come back alphabetical.
#[test]
fn serde_json_keeps_keys_in_the_order_written() {
    let value: Value = serde_json::from_str(r#"{"zulu": 1, "alpha": 2}"#).unwrap();
    assert_eq!(
        serde_json::to_string(&value).unwrap(),
        r#"{"zulu":1,"alpha":2}"#
    );
}

/// The order the answer fields are written in: `seen` first so the model
/// looks before it chooses, `left` next so what is still left of the whole
/// goal is written before the model chooses, and `progress` last because
/// it is the note for the next turn, true once the action is done. The
/// order is behaviour, not style: the server makes the model fill the
/// fields in the order the schema writes them.
const FIELD_ORDER: [&str; 13] = [
    "seen",
    "left",
    "action",
    "target",
    "x",
    "y",
    "text",
    "replace",
    "submit",
    "amount",
    "why_risky",
    "risky",
    "progress",
];

#[tokio::test]
async fn the_request_body_writes_the_answer_fields_in_order() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("click", ""),
        answer("click", ""),
    ]));
    let mut policy = DirectPolicy::new(model.clone());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = WindowInfo {
        title: "Window".into(),
        class: "test".into(),
    };
    for _ in 0..2 {
        policy
            .next_step(context(&ledger, &frame, &window), &recorder)
            .await
            .unwrap();
    }
    // The prompt cache needs byte-identical bodies for identical input:
    // two identical calls must write the same text.
    let bodies: Vec<String> = model
        .requests()
        .iter()
        .map(|request| serde_json::to_string(&request.schema.as_ref().unwrap().1).unwrap())
        .collect();
    assert_eq!(bodies[0], bodies[1]);
    let body = &bodies[0];
    // Every property key appears, in this order. Each key is searched as
    // `"key":` so the entries of the `required` array, which carry the
    // same names without a colon, cannot match.
    let mut written_at = 0;
    for field in FIELD_ORDER {
        let at = body
            .find(&format!("\"{field}\":"))
            .unwrap_or_else(|| panic!("the body does not write {field}"));
        assert!(
            at > written_at,
            "{field} is written at byte {at}, out of order"
        );
        written_at = at;
    }
    // `required` lists the same fields in the same order.
    assert_eq!(required_fields(body), FIELD_ORDER);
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
                    why_risky: String::new(),
                    left: String::new(),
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
            why_risky: String::new(),
            left: String::new(),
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
                why_risky: String::new(),
                left: String::new(),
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
            why_risky: String::new(),
            left: String::new(),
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

#[tokio::test]
async fn the_left_field_travels_with_the_answer() {
    // The parser keeps the model's own words; the engine decides what to do
    // with them.
    let mut value = answer("done", "all done");
    value["left"] = json!("send the report, confirm delivery");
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
        Step::Done {
            message: "all done".into(),
            left: "send the report, confirm delivery".into(),
        }
    );
}

#[tokio::test]
async fn filler_left_words_count_as_empty_through_the_policy() {
    // A filler word means "nothing is left", so a done answer is not held
    // open by it. Case and trailing punctuation do not matter.
    for filler in ["none", "Nothing", "n/a", "N/A.", "-", "not applicable"] {
        let mut value = answer("done", "all done");
        value["left"] = json!(filler);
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
            Step::Done {
                message: "all done".into(),
                left: String::new(),
            },
            "filler {filler:?}"
        );
    }
}

#[tokio::test]
async fn an_answer_without_left_still_ends_the_run() {
    // The schema asks for left, but an older server or a different model may
    // omit it: it counts as empty, and the old behaviour stands. The shared
    // `answer()` helper carries no left field on purpose.
    let model = Arc::new(FakeChatModel::from_json(vec![answer("done", "all done")]));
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
        Step::Done {
            message: "all done".into(),
            left: String::new(),
        }
    );
}

#[test]
fn the_prompt_names_left_and_stays_within_the_token_ceiling() {
    let prompt = core_engine::direct::SYSTEM_PROMPT;
    assert!(prompt.contains("\"left\" lists the parts of the goal"));
    assert!(prompt.contains("Use \"done\" only when \"left\" is empty"));
    // The hard ceiling of `bench lint`, in its own estimate: characters over
    // four. The split prompt is the direct prompt plus the follow-up
    // sentences, so it stays well under as well.
    let tokens = prompt.chars().count() / 4;
    assert!(tokens < 900, "the direct prompt is about {tokens} tokens");
    let split_tokens = core_engine::split::SYSTEM_PROMPT.chars().count() / 4;
    assert!(
        split_tokens < 900,
        "the split prompt is about {split_tokens} tokens"
    );
}
