// Lost-click note tests; they use only the scripted fakes in `common`.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use agent_types::{Action, ChatPart, ChatRequest, Effort, Frame, MouseButton, NormPoint};
use common::*;
use core_engine::{GrowingPolicy, LastAction, Ledger, Policy, StepContext};
use serde_json::{Value, json};

/// The exact note the growing policy adds; pinned word for word.
const NOTE: &str = "That click may have been lost: the screen shows almost no change. Compare it with the screenshot before, also small things such as a colour or a count. If the click took effect, go on. If it did not, do the same click once more before you try another way.";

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

fn click_last(at: NormPoint, changed: f64) -> LastAction {
    LastAction::new(
        Action::Click {
            at,
            button: MouseButton::Left,
            count: 1,
        },
        "some button",
        changed,
    )
}

fn context<'a>(
    ledger: &'a Ledger,
    frame: &'a Frame,
    tick: u32,
    last: Option<&'a LastAction>,
) -> StepContext<'a> {
    StepContext {
        goal: "test goal",
        ledger,
        frame,
        window: None,
        tick,
        last,
        effort: Effort::Low,
        turn_limit: Some(20),
    }
}

async fn next(
    policy: &mut GrowingPolicy,
    ledger: &Ledger,
    frame: &Frame,
    tick: u32,
    last: Option<&LastAction>,
) {
    let recorder = FakeRecorder::default();
    policy
        .next_step(context(ledger, frame, tick, last), &recorder)
        .await
        .unwrap();
}

/// The text zones of the newest user turn, joined like the trace prompt.
fn user_text(request: &ChatRequest) -> String {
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

/// True when the request ends its volatile tail with the note: the note is
/// its own line after the "Last action" line, before the picture.
fn shows_note(request: &ChatRequest) -> bool {
    user_text(request).ends_with(NOTE)
}

/// `after` keeps `before` as its beginning, message for message; the note
/// must not disturb the cached prefix of later requests.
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

#[tokio::test]
async fn the_note_shows_below_the_fraction_and_not_at_it() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("first"),
        answer("second"),
        answer("third"),
        answer("fourth"),
    ]));
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_retry_lost_click(true);
    let ledger = Ledger::new();
    let frame = frame(1);
    let spot_a = NormPoint::new(0.5, 0.5);
    let spot_b = NormPoint::new(0.7, 0.3);
    let spot_c = NormPoint::new(0.9, 0.1);

    // Turn 0: fresh, no last action: no note.
    next(&mut policy, &ledger, &frame, 0, None).await;
    // Turn 1: a click that changed the screen not at all: the note.
    let last_zero = click_last(spot_a, 0.0);
    next(&mut policy, &ledger, &frame, 1, Some(&last_zero)).await;
    // Turn 2: 0.0019 is still below 0.002, at a different spot: the note.
    let last_tiny = click_last(spot_b, 0.0019);
    next(&mut policy, &ledger, &frame, 2, Some(&last_tiny)).await;
    // Turn 3: 0.002 is at the fraction, not below: no note.
    let last_at = click_last(spot_c, 0.002);
    next(&mut policy, &ledger, &frame, 3, Some(&last_at)).await;

    let requests = model.requests();
    assert_eq!(requests.len(), 4);
    assert!(!shows_note(&requests[0]));
    assert!(shows_note(&requests[1]), "{}", user_text(&requests[1]));
    assert!(shows_note(&requests[2]));
    assert!(!shows_note(&requests[3]), "{}", user_text(&requests[3]));
    // The note stands as its own line after the "Last action" line.
    let noted = user_text(&requests[1]);
    let last_action = noted.find("Last action:").unwrap();
    let note = noted.find(NOTE).unwrap();
    assert!(last_action < note, "{noted}");
    // The note stays in the conversation: the next request keeps the noted
    // request as its prefix.
    assert_prefix(&requests[1], &requests[2]);
}

#[tokio::test]
async fn the_note_is_not_for_other_actions() {
    let model = Arc::new(FakeChatModel::from_json(
        (0..6).map(|n| answer(&format!("answer {n}"))).collect(),
    ));
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_retry_lost_click(true);
    let ledger = Ledger::new();
    let frame = frame(1);
    let at = NormPoint::new(0.5, 0.5);

    next(&mut policy, &ledger, &frame, 0, None).await;
    let lasts = [
        LastAction::new(Action::Hover { at }, "row", 0.0),
        LastAction::new(
            Action::Press {
                combo: "enter".parse().unwrap(),
            },
            "field",
            0.0,
        ),
        LastAction::new(
            Action::Fill {
                at,
                text: "hello".into(),
                replace: false,
                submit: false,
            },
            "field",
            0.0,
        ),
        LastAction::new(Action::Scroll { at, dx: 0, dy: 5 }, "list", 0.0),
        LastAction::new(Action::Wait { ms: 100 }, "nowhere", 0.0),
    ];
    for (tick, last) in lasts.iter().enumerate() {
        next(&mut policy, &ledger, &frame, tick as u32 + 1, Some(last)).await;
    }

    let requests = model.requests();
    assert_eq!(requests.len(), 6);
    for request in &requests {
        assert!(!user_text(request).contains("may have been lost"));
    }
}

#[tokio::test]
async fn once_per_spot_and_again_for_a_different_spot() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("first"),
        answer("second"),
        answer("third"),
        answer("fourth"),
    ]));
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_retry_lost_click(true);
    let ledger = Ledger::new();
    let frame = frame(1);
    let spot_a = NormPoint::new(0.5, 0.5);
    let spot_a_again = NormPoint::new(0.51, 0.51);
    let spot_b = NormPoint::new(0.8, 0.2);

    next(&mut policy, &ledger, &frame, 0, None).await;
    // The click at spot_a earns the note, and spot_a is remembered.
    let first = click_last(spot_a, 0.0);
    next(&mut policy, &ledger, &frame, 1, Some(&first)).await;
    // The repeat click within 0.02 of spot_a in both coordinates earns no
    // second note.
    let repeat = click_last(spot_a_again, 0.0);
    next(&mut policy, &ledger, &frame, 2, Some(&repeat)).await;
    // A click at a different spot earns the note again.
    let elsewhere = click_last(spot_b, 0.0);
    next(&mut policy, &ledger, &frame, 3, Some(&elsewhere)).await;

    let requests = model.requests();
    assert_eq!(requests.len(), 4);
    assert!(!shows_note(&requests[0]));
    assert!(shows_note(&requests[1]), "{}", user_text(&requests[1]));
    assert!(!shows_note(&requests[2]), "{}", user_text(&requests[2]));
    assert!(shows_note(&requests[3]), "{}", user_text(&requests[3]));
}

#[tokio::test]
async fn off_keeps_the_requests_unchanged() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("first"),
        answer("second"),
        answer("third"),
    ]));
    // The option is off by default: no builder call at all.
    let mut policy = GrowingPolicy::new(model.clone(), 8);
    let ledger = Ledger::new();
    let frame = frame(1);
    let spot_a = NormPoint::new(0.5, 0.5);

    next(&mut policy, &ledger, &frame, 0, None).await;
    let first = click_last(spot_a, 0.0);
    next(&mut policy, &ledger, &frame, 1, Some(&first)).await;
    let repeat = click_last(spot_a, 0.0);
    next(&mut policy, &ledger, &frame, 2, Some(&repeat)).await;

    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    for request in &requests {
        assert!(!user_text(request).contains("may have been lost"));
        assert!(!all_text_of(request).contains("may have been lost"));
    }
    // The volatile tail still ends at the "Last action" line, byte for byte
    // as before: nothing was appended after it.
    assert!(user_text(&requests[1]).ends_with("(0.000)."));
    assert_eq!(policy.system_prompt(), core_engine::direct::SYSTEM_PROMPT);
}

fn all_text_of(request: &ChatRequest) -> String {
    request
        .turns
        .iter()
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
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[tokio::test]
async fn the_note_reaches_a_fresh_request_too() {
    // One picture: every turn after the first restarts the conversation,
    // so the second and third requests are fresh ones.
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("first"),
        answer("second"),
        answer("third"),
    ]));
    let mut policy = GrowingPolicy::new(model.clone(), 1).with_retry_lost_click(true);
    let ledger = Ledger::new();
    let frame = frame(1);
    let spot_a = NormPoint::new(0.5, 0.5);

    next(&mut policy, &ledger, &frame, 0, None).await;
    let first = click_last(spot_a, 0.0);
    next(&mut policy, &ledger, &frame, 1, Some(&first)).await;
    let repeat = click_last(spot_a, 0.0);
    next(&mut policy, &ledger, &frame, 2, Some(&repeat)).await;

    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    // The fresh requests carry the goal zone again.
    for request in &requests[1..] {
        assert_eq!(request.turns.len(), 2);
        assert!(user_text(request).contains("Goal: test goal"));
    }
    // The lost click earns the note in the fresh request; the repeat click
    // on the same spot earns none, fresh or continued.
    assert!(shows_note(&requests[1]), "{}", user_text(&requests[1]));
    assert!(!shows_note(&requests[2]), "{}", user_text(&requests[2]));
}
