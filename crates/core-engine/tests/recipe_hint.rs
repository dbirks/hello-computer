// Recipe-hint tests use only the scripted fakes in `common`.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use agent_types::{ChatPart, ChatRequest, Effort, Frame, ModelError, TraceEvent};
use common::*;
use core_engine::recipe_hint::{RecipeHint, escalation_reason, is_recipe_hint_reason};
use core_engine::replay::{Recipe, RecipeAction, RecipeStep};
use core_engine::{GrowingPolicy, Ledger, Policy, Step, StepContext};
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
    recorder: &FakeRecorder,
) -> Result<Step, ModelError> {
    policy
        .next_step(context(ledger, frame, tick), recorder)
        .await
}

/// A recipe with the two steps the task's example shows, so the paragraph
/// is easy to pin in the assertions.
fn recipe() -> Recipe {
    Recipe {
        goal: "Read the report".into(),
        steps: vec![
            RecipeStep::new(RecipeAction::new("click"), "Search in the sidebar", false),
            RecipeStep::new(
                RecipeAction {
                    text: "QUERY".into(),
                    submit: true,
                    ..RecipeAction::new("type")
                },
                "Search field",
                false,
            ),
        ],
    }
}

const HINT_MARK: &str = "An earlier run finished a similar task";

/// One step for the paragraph-shape tests below.
fn step(kind: &str, target: &str) -> RecipeStep {
    RecipeStep::new(RecipeAction::new(kind), target, false)
}

/// A recipe with the given steps, for the paragraph-shape tests.
fn recipe_with(steps: Vec<RecipeStep>) -> Recipe {
    Recipe {
        goal: "Read the report".into(),
        steps,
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

fn all_text(request: &ChatRequest) -> String {
    request
        .turns
        .iter()
        .map(turn_text)
        .collect::<Vec<_>>()
        .join("\n")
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

/// Byte-for-byte equality of two requests: roles, text parts, image arcs,
/// schema, effort and token ceiling.
fn assert_same_request(expected: &ChatRequest, actual: &ChatRequest) {
    assert_eq!(expected.schema, actual.schema);
    assert_eq!(expected.effort, actual.effort);
    assert_eq!(expected.max_tokens, actual.max_tokens);
    assert_eq!(expected.turns.len(), actual.turns.len());
    for (expected, actual) in expected.turns.iter().zip(&actual.turns) {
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
                _ => panic!("request part changed kind"),
            }
        }
    }
}

fn hint_escalations(recorder: &FakeRecorder) -> Vec<(u32, String)> {
    recorder
        .events()
        .into_iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { tick, reason } => Some((tick, reason)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_paragraph_is_only_in_the_first_message_and_the_prefix_stays() {
    let values: Vec<Value> = (0..3).map(|n| answer(&format!("answer {n}"))).collect();
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_recipe_hint(Some(recipe()));
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..3).map(frame).collect();

    for tick in 0..3u32 {
        if tick > 0 {
            ledger.push(format!("fact {tick}"));
        }
        next(
            &mut policy,
            &ledger,
            &frames[tick as usize],
            tick,
            &recorder,
        )
        .await
        .unwrap();
    }

    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    // The first user message carries the paragraph between the goal zone
    // and the volatile part.
    let first = &requests[0].turns[1].parts;
    assert_eq!(first.len(), 4);
    match &first[0] {
        ChatPart::Text(text) => assert!(text.contains("Goal: test goal"), "{text}"),
        _ => panic!("the goal zone was not text"),
    }
    match &first[1] {
        ChatPart::Text(text) => {
            assert!(text.contains(HINT_MARK), "{text}");
            assert!(
                text.contains("Its goal was: \"Read the report\"."),
                "{text}"
            );
            assert!(
                text.contains("1. click \"Search in the sidebar\""),
                "{text}"
            );
            assert!(
                text.contains("2. type \"QUERY\" in \"Search field\" and press Enter"),
                "{text}"
            );
        }
        _ => panic!("the hint paragraph was not text"),
    }
    match &first[2] {
        ChatPart::Text(text) => {
            assert!(text.contains("Window: unknown"), "{text}");
            assert!(text.contains("Turn 1 of 20."), "{text}");
        }
        _ => panic!("the volatile part was not text"),
    }
    match &first[3] {
        ChatPart::Image(image) => assert!(Arc::ptr_eq(image, &frames[0].image)),
        _ => panic!("the screenshot was not last"),
    }
    // No later message repeats it: the paragraph stays only in the first
    // message of the conversation, which later requests keep as prefix.
    for request in &requests[1..] {
        assert_eq!(all_text(request).matches(HINT_MARK).count(), 1);
        let last_user = request.turns.last().unwrap();
        assert!(
            !turn_text(last_user).contains(HINT_MARK),
            "{}",
            turn_text(last_user)
        );
    }
    assert_prefix(&requests[0], &requests[1]);
    assert_prefix(&requests[1], &requests[2]);
}

#[tokio::test]
async fn one_escalation_names_the_hint_on_the_first_turn_only() {
    let values: Vec<Value> = (0..3).map(|n| answer(&format!("answer {n}"))).collect();
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = GrowingPolicy::new(model, 8).with_recipe_hint(Some(recipe()));
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..3).map(frame).collect();
    for tick in 0..3u32 {
        if tick > 0 {
            ledger.push(format!("fact {tick}"));
        }
        next(
            &mut policy,
            &ledger,
            &frames[tick as usize],
            tick,
            &recorder,
        )
        .await
        .unwrap();
    }
    let escalations = hint_escalations(&recorder);
    assert_eq!(escalations, vec![(0, "recipe_hint (2 steps)".to_owned())]);
    // The record comes before the first request that carries the paragraph.
    let events = recorder.events();
    let hint_at = events
        .iter()
        .position(|event| matches!(event, TraceEvent::Escalation { .. }))
        .unwrap();
    let first_request_at = events
        .iter()
        .position(|event| matches!(event, TraceEvent::PlannerRequest { .. }))
        .unwrap();
    assert!(hint_at < first_request_at);
}

#[tokio::test]
async fn no_recipe_keeps_every_request_byte_for_byte_plain() {
    // The option off, at the policy level: `with_recipe_hint(None)` makes
    // the same requests as a policy that was never given the option.
    let values: Vec<Value> = (0..3).map(|n| answer(&format!("answer {n}"))).collect();
    let plain_model = Arc::new(FakeChatModel::from_json(values.clone()));
    let none_model = Arc::new(FakeChatModel::from_json(values));
    let mut plain = GrowingPolicy::new(plain_model.clone(), 8);
    let mut none = GrowingPolicy::new(none_model.clone(), 8).with_recipe_hint(None);
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..3).map(frame).collect();
    for tick in 0..3u32 {
        if tick > 0 {
            ledger.push(format!("fact {tick}"));
        }
        next(&mut plain, &ledger, &frames[tick as usize], tick, &recorder)
            .await
            .unwrap();
        next(&mut none, &ledger, &frames[tick as usize], tick, &recorder)
            .await
            .unwrap();
    }
    let plain_requests = plain_model.requests();
    let none_requests = none_model.requests();
    assert_eq!(plain_requests.len(), 3);
    for (expected, actual) in plain_requests.iter().zip(&none_requests) {
        assert_same_request(expected, actual);
    }
    assert!(hint_escalations(&recorder).is_empty());
    assert!(!all_text(&plain_requests[0]).contains(HINT_MARK));
}

#[tokio::test]
async fn a_correction_still_restates_the_goal_with_the_hint_present() {
    let values = vec![
        answer("old-answer-marker"),
        json!({"goal": "restated goal"}),
        answer("new-answer-marker"),
    ];
    let model = Arc::new(FakeChatModel::from_json(values));
    let mut policy = GrowingPolicy::new(model.clone(), 8).with_recipe_hint(Some(recipe()));
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let first_frame = frame(1);
    next(&mut policy, &ledger, &first_frame, 0, &recorder)
        .await
        .unwrap();

    ledger.push("UserUpdate: use the other goal");
    let second_frame = frame(2);
    next(&mut policy, &ledger, &second_frame, 1, &recorder)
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
    // The fresh conversation carries the hint again in its first message.
    assert!(text.contains(HINT_MARK), "{text}");
    assert!(!text.contains("old-answer-marker"), "{text}");
    // One record for the whole run, on the first turn.
    assert_eq!(
        hint_escalations(&recorder),
        vec![(0, "recipe_hint (2 steps)".to_owned())]
    );
}

#[tokio::test]
async fn a_restart_for_the_image_limit_carries_the_hint_again() {
    let values: Vec<Value> = (0..3).map(|n| answer(&format!("answer {n}"))).collect();
    let model = Arc::new(FakeChatModel::from_json(values));
    // A limit of one image makes every turn after the first a fresh
    // request.
    let mut policy = GrowingPolicy::new(model.clone(), 1).with_recipe_hint(Some(recipe()));
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frames: Vec<Frame> = (0..3).map(frame).collect();
    for tick in 0..3u32 {
        if tick > 0 {
            ledger.push(format!("fact {tick}"));
        }
        next(
            &mut policy,
            &ledger,
            &frames[tick as usize],
            tick,
            &recorder,
        )
        .await
        .unwrap();
    }
    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    for request in &requests {
        assert_eq!(request.turns.len(), 2);
        assert!(
            all_text(request).contains(HINT_MARK),
            "{}",
            all_text(request)
        );
        assert!(all_text(request).contains("Goal: test goal"));
    }
    assert_eq!(
        hint_escalations(&recorder),
        vec![(0, "recipe_hint (2 steps)".to_owned())]
    );
}

#[test]
fn the_intro_is_word_for_word_and_carries_the_goal() {
    let hint = RecipeHint::new(&recipe_with(vec![]));
    assert_eq!(
        hint.paragraph(),
        "An earlier run finished a similar task with these steps. Its goal \
         was: \"Read the report\". Names, texts and places may differ now. \
         Use the steps as a guide only, trust the screenshot, skip what does \
         not fit, and never copy an address, name or amount from it that the \
         present goal does not give."
    );
    assert_eq!(hint.steps(), 0);
}

#[test]
fn every_action_kind_has_one_line_shape() {
    let steps = vec![
        step("click", "Search in the sidebar"),
        RecipeStep::new(
            RecipeAction {
                text: "QUERY".into(),
                submit: true,
                ..RecipeAction::new("type")
            },
            "Search field",
            false,
        ),
        step("scroll_down", ""),
        RecipeStep::new(
            RecipeAction {
                keys: "ctrl+s".into(),
                ..RecipeAction::new("press")
            },
            "",
            false,
        ),
        step("double_click", "a row"),
        step("right_click", "a row"),
        step("middle_click", "a row"),
        step("hover", "a row"),
        step("scroll_up", ""),
        step("scroll_left", ""),
        step("scroll_right", ""),
    ];
    let hint = RecipeHint::new(&recipe_with(steps));
    let lines: Vec<&str> = hint.paragraph().lines().skip(1).collect();
    assert_eq!(
        lines,
        [
            "1. click \"Search in the sidebar\"",
            "2. type \"QUERY\" in \"Search field\" and press Enter",
            "3. scroll down",
            "4. press ctrl+s",
            "5. double-click \"a row\"",
            "6. right-click \"a row\"",
            "7. middle-click \"a row\"",
            "8. hover over \"a row\"",
            "9. scroll up",
            "10. scroll left",
            "11. scroll right",
        ]
    );
}

#[test]
fn fills_name_replace_and_submit_their_way() {
    let replace = RecipeStep::new(
        RecipeAction {
            text: "NEW".into(),
            replace: true,
            ..RecipeAction::new("fill")
        },
        "Search field",
        false,
    );
    let clear = RecipeStep::new(
        RecipeAction {
            replace: true,
            submit: true,
            ..RecipeAction::new("fill")
        },
        "Search field",
        false,
    );
    let hint = RecipeHint::new(&recipe_with(vec![replace, clear]));
    assert_eq!(
        hint.paragraph().lines().skip(1).collect::<Vec<_>>(),
        [
            "1. replace the text in \"Search field\" with \"NEW\"",
            "2. clear \"Search field\" and press Enter",
        ]
    );
}

#[test]
fn waits_and_targetless_steps_that_are_not_keys_or_scrolls_go_out() {
    let steps = vec![
        step("wait", "nowhere"),
        step("click", "  "),
        step("type", ""),
        step("key", ""),
        RecipeStep::new(
            RecipeAction {
                keys: "enter".into(),
                ..RecipeAction::new("press")
            },
            "",
            false,
        ),
        step("scroll_down", ""),
        step("click", "Send"),
    ];
    // "key" with no combination goes out like the waits; the "press"
    // with "enter" stays even without a target.
    let hint = RecipeHint::new(&recipe_with(steps));
    let lines: Vec<&str> = hint.paragraph().lines().skip(1).collect();
    assert_eq!(
        lines,
        ["1. press enter", "2. scroll down", "3. click \"Send\""]
    );
    assert_eq!(hint.steps(), 3);
}

#[test]
fn unknown_kinds_never_reach_the_planner() {
    let hint = RecipeHint::new(&recipe_with(vec![step("explode", "the sun")]));
    assert_eq!(hint.steps(), 0);
    assert_eq!(hint.paragraph().lines().count(), 1);
}

#[test]
fn more_than_25_steps_are_cut_with_a_last_line() {
    let steps: Vec<RecipeStep> = (0..26)
        .map(|n| step("click", &format!("row {n}")))
        .collect();
    let hint = RecipeHint::new(&recipe_with(steps));
    let lines: Vec<&str> = hint.paragraph().lines().skip(1).collect();
    assert_eq!(lines.len(), 26);
    assert_eq!(lines[24], "25. click \"row 24\"");
    assert_eq!(lines[25], "(more steps followed)");
    assert_eq!(hint.steps(), 25);
    // Exactly 25 steps carry no marker.
    let steps: Vec<RecipeStep> = (0..25)
        .map(|n| step("click", &format!("row {n}")))
        .collect();
    let hint = RecipeHint::new(&recipe_with(steps));
    assert!(!hint.paragraph().contains("(more steps followed)"));
    assert_eq!(hint.steps(), 25);
}

#[test]
fn texts_are_cut_at_80_characters_and_line_breaks_become_spaces() {
    let long = "x".repeat(100);
    let multiline = RecipeStep::new(
        RecipeAction {
            text: "a\rbreak".into(),
            ..RecipeAction::new("type")
        },
        "two\nlines",
        false,
    );
    let recipe = Recipe {
        goal: "g".repeat(120),
        steps: vec![step("click", &long), multiline],
    };
    let hint = RecipeHint::new(&recipe);
    let text = hint.paragraph();
    assert!(text.contains(&"x".repeat(80)), "{text}");
    assert!(!text.contains(&"x".repeat(81)), "{text}");
    assert!(text.contains(&"g".repeat(80)), "{text}");
    assert!(text.contains("type \"a break\" in \"two lines\""), "{text}");
    assert!(!text.contains('\r'), "{text}");
}

#[test]
fn the_reason_and_the_bench_predicate_agree() {
    assert_eq!(escalation_reason(4), "recipe_hint (4 steps)");
    assert!(is_recipe_hint_reason("recipe_hint (25 steps)"));
    assert!(!is_recipe_hint_reason("aim_moved (12)"));
    assert!(!is_recipe_hint_reason("decider_error"));
    assert!(!is_recipe_hint_reason("user_correction"));
}
