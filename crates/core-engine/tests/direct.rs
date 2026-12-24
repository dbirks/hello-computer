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
        turn_limit: None,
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
        },
        Step::Act {
            action: Action::Hover { at },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
            why_risky: String::new(),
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
        },
        Step::Act {
            action: Action::Press {
                combo: "ctrl+a".parse::<KeyCombo>().unwrap(),
            },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
            why_risky: String::new(),
        },
        Step::Act {
            action: Action::Scroll { at, dx: 0, dy: 5 },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
            why_risky: String::new(),
        },
        Step::Act {
            action: Action::Scroll { at, dx: 0, dy: -5 },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
            why_risky: String::new(),
        },
        Step::Act {
            action: Action::Wait { ms: 1000 },
            target: "target".into(),
            note: Some("new fact".into()),
            risk: false,
            why_risky: String::new(),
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
    // Every answer carries these seven; the fields that apply to some
    // actions only are optional.
    let required = schema["required"].as_array().unwrap();
    let required: Vec<&str> = required
        .iter()
        .map(|value| value.as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        required,
        ["seen", "action", "target", "x", "y", "progress", "risky"]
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
/// looks before it chooses, `progress` last because it is the note for
/// the next turn, true once the action is done. The order is behaviour,
/// not style: the server makes the model fill the fields in the order
/// the schema writes them.
const FIELD_ORDER: [&str; 12] = [
    "seen",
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

/// The fields the schema keeps required: every answer carries them; the
/// fields that apply to some actions only are optional.
const REQUIRED_FIELDS: [&str; 7] = ["seen", "action", "target", "x", "y", "progress", "risky"];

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
    // `required` lists the core fields, in the same order.
    assert_eq!(required_fields(body), REQUIRED_FIELDS);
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
async fn a_run_without_corrections_keeps_the_old_calls_and_prompts() {
    // One scripted answer and one call: a restatement call would find the
    // queue empty and fail the step, so the Done proves there was none. The
    // goal and ledger zone stays byte for byte the old one: the "Goal now"
    // line only exists after a correction.
    let model = Arc::new(FakeChatModel::from_json(vec![answer("done", "finished")]));
    let mut policy = DirectPolicy::new(model.clone());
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
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(model.requests().len(), 1);
    assert_eq!(
        text_a(&model.requests()[0]),
        "Goal: test goal\n\nSo far:\nNothing yet."
    );
    assert!(
        !recorder
            .events()
            .iter()
            .any(|event| matches!(event, agent_types::TraceEvent::GoalRestated { .. })),
        "a run without corrections never restates the goal"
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
async fn a_click_without_coordinates_is_a_bad_response() {
    // SAFETY: the schema requires x and y on every answer, but a click that
    // drops them must stay an error: the parser may never guess (0, 0) and
    // click the top-left corner.
    let mut value = answer("click", "");
    value.as_object_mut().unwrap().remove("x");
    value.as_object_mut().unwrap().remove("y");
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

#[tokio::test]
async fn a_risky_answer_without_why_risky_still_carries_the_risk() {
    // SAFETY: the schema leaves why_risky out for actions that are not
    // risky, and a risky answer without one must still reach the
    // confirmation with the engine's generic text; the risk flag may never
    // be lost on the way.
    let mut value = answer("click", "");
    value["risky"] = json!(true);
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
    match step {
        Step::Act {
            risk, why_risky, ..
        } => {
            assert!(risk, "the risk flag must survive a missing why_risky");
            assert!(why_risky.is_empty());
        }
        other => panic!("wrong step kind: {other:?}"),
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

fn context_with_turn<'a>(
    ledger: &'a Ledger,
    frame: &'a agent_types::Frame,
    window: &'a WindowInfo,
    tick: u32,
    turn_limit: Option<u32>,
) -> StepContext<'a> {
    StepContext {
        goal: "test goal",
        ledger,
        frame,
        window: Some(window),
        tick,
        last: None,
        effort: Effort::Low,
        turn_limit,
    }
}

fn text_part(request: &agent_types::ChatRequest, index: usize) -> String {
    match &request.turns[1].parts[index] {
        ChatPart::Text(text) => text.clone(),
        ChatPart::Image(_) => panic!("a text zone was an image"),
    }
}

#[tokio::test]
async fn the_turn_line_sits_in_the_volatile_tail_only() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("click", ""),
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
    // The start of a fourteen-turn run: the plain count, exact.
    policy
        .next_step(
            context_with_turn(&ledger, &frame, &window, 4, Some(14)),
            &recorder,
        )
        .await
        .unwrap();
    // The threshold turn, and the last turn, carry the warning.
    policy
        .next_step(
            context_with_turn(&ledger, &frame, &window, 11, Some(14)),
            &recorder,
        )
        .await
        .unwrap();
    policy
        .next_step(
            context_with_turn(&ledger, &frame, &window, 13, Some(14)),
            &recorder,
        )
        .await
        .unwrap();
    let requests = model.requests();
    let tails: Vec<String> = (0..3).map(|index| text_part(&requests[index], 1)).collect();
    assert_eq!(
        tails[0],
        "Turn 5 of 14.\nWindow: Window\nLast action: none. Screen changed: not applicable."
    );
    assert_eq!(
        tails[1],
        "Turn 12 of 14. Few turns remain: finish, or ask the user for what is missing.\nWindow: Window\nLast action: none. Screen changed: not applicable."
    );
    assert_eq!(
        tails[2],
        "Turn 14 of 14. Few turns remain: finish, or ask the user for what is missing.\nWindow: Window\nLast action: none. Screen changed: not applicable."
    );
    // The line is only in the tail: the goal and ledger zone and the
    // system prompt never mention turns. The system prompt itself stays
    // pinned byte for byte by the split tests.
    for request in &requests {
        assert!(!text_part(request, 0).contains("Turn "));
    }
    assert!(!policy.system_prompt().contains("Turn "));
}

#[tokio::test]
async fn without_a_turn_limit_the_tail_has_no_turn_line() {
    let model = Arc::new(FakeChatModel::from_json(vec![answer("click", "")]));
    let mut policy = DirectPolicy::new(model.clone());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = WindowInfo {
        title: "Window".into(),
        class: "test".into(),
    };
    policy
        .next_step(context(&ledger, &frame, &window), &recorder)
        .await
        .unwrap();
    assert_eq!(
        text_part(&model.requests()[0], 1),
        "Window: Window\nLast action: none. Screen changed: not applicable."
    );
}
