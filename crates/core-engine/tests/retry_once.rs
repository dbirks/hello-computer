// Retry-once prompt tests; they use only the scripted fakes.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::{ChatModel, ChatPart, ChatRole};
use common::*;
use core_engine::{DirectPolicy, GrowingPolicy, LastAction, Ledger, Policy, ReplayPolicy, direct};
use replay_support::*;

/// The text of the system turn of a request: the planner instructions the
/// policy sent.
fn system_text(request: &agent_types::ChatRequest) -> String {
    request
        .turns
        .iter()
        .filter(|turn| turn.role == ChatRole::System)
        .flat_map(|turn| turn.parts.iter())
        .filter_map(|part| match part {
            ChatPart::Text(text) => Some(text.as_str()),
            ChatPart::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_option_off_prompt_is_the_base_byte_for_byte_for_both_policies() {
    let model: Arc<dyn ChatModel> = Arc::new(FakeChatModel::new(vec![]));
    let direct_policy = DirectPolicy::new(model.clone());
    assert_eq!(direct_policy.system_prompt(), direct::SYSTEM_PROMPT);
    let growing_policy = GrowingPolicy::new(model, 4);
    assert_eq!(growing_policy.system_prompt(), direct::SYSTEM_PROMPT);
}

#[test]
fn the_option_on_replaces_one_line_and_keeps_the_rest_for_both_policies() {
    let model: Arc<dyn ChatModel> = Arc::new(FakeChatModel::new(vec![]));
    let expected = direct::system_prompt(false, false, true);
    let direct_policy = DirectPolicy::new(model.clone()).with_retry_once(true);
    assert_eq!(direct_policy.system_prompt(), expected);
    let growing_policy = GrowingPolicy::new(model, 4).with_retry_once(true);
    assert_eq!(growing_policy.system_prompt(), expected);
    // The new line stands exactly once, the old line is gone, and swapping
    // the new line back for the old one gives the base prompt back exactly,
    // so nothing else changed.
    assert_eq!(expected.matches(direct::RETRY_ONCE_LINE).count(), 1);
    assert!(!expected.contains(direct::DID_NOT_WORK_LINE));
    assert_eq!(
        expected.replace(direct::RETRY_ONCE_LINE, direct::DID_NOT_WORK_LINE),
        direct::SYSTEM_PROMPT
    );
}

#[test]
fn the_option_on_composes_with_both_typing_options_in_any_order() {
    let model: Arc<dyn ChatModel> = Arc::new(FakeChatModel::new(vec![]));
    let expected = direct::system_prompt(true, true, true);
    // The builder order must not matter, for either policy.
    let direct_policy = DirectPolicy::new(model.clone())
        .with_retry_once(true)
        .with_one_step_typing(true)
        .with_type_at_cursor(true);
    assert_eq!(direct_policy.system_prompt(), expected);
    let growing_policy = GrowingPolicy::new(model, 4)
        .with_type_at_cursor(true)
        .with_retry_once(true)
        .with_one_step_typing(true);
    assert_eq!(growing_policy.system_prompt(), expected);
    // The typing options keep their own effects: the sentence still ends
    // the "type" line and the paragraph follows after it.
    let line = expected
        .lines()
        .find(|line| line.starts_with("- \"type\" fills a text field"))
        .unwrap();
    assert!(line.ends_with(direct::ONE_STEP_TYPING_TEXT));
    assert!(expected.contains(&format!(
        "{}\n{}",
        direct::ONE_STEP_TYPING_TEXT,
        direct::TYPE_AT_CURSOR_TEXT
    )));
    // And the retry-once line replaced the old one, once.
    assert_eq!(expected.matches(direct::RETRY_ONCE_LINE).count(), 1);
    assert!(!expected.contains(direct::DID_NOT_WORK_LINE));
    // Removing all three changes gives the base prompt back exactly.
    assert_eq!(
        expected
            .replace(direct::RETRY_ONCE_LINE, direct::DID_NOT_WORK_LINE)
            .replace(&format!("\n{}", direct::TYPE_AT_CURSOR_TEXT), "")
            .replace(direct::ONE_STEP_TYPING_TEXT, ""),
        direct::SYSTEM_PROMPT
    );
}

fn click_action() -> agent_types::Action {
    agent_types::Action::Click {
        at: agent_types::NormPoint::new(0.5, 0.5),
        button: agent_types::MouseButton::Left,
        count: 1,
    }
}

#[tokio::test]
async fn replay_with_growing_sends_the_new_prompt_when_the_option_is_on() {
    // A recipe of two steps. Step 1 runs from the recipe; the decider
    // reports step 2 as covered, so the inner growing policy takes that
    // turn with a fresh request carrying its system prompt.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click", "Step two",
    )]));
    let mut policy = ReplayPolicy::new(
        Arc::clone(&planner) as Arc<dyn ChatModel>,
        ScriptedDecider::new(vec![pass(), covered()]),
        Some(recipe(
            "same",
            vec![
                recipe_step("Step one", false),
                recipe_step("Step two", false),
            ],
        )),
    )
    .with_planner_policy(Box::new(
        GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8).with_retry_once(true),
    ));
    let frame = frame(0);
    let mut ledger = Ledger::new();
    let recorder = FakeRecorder::default();

    // Turn 0: recipe step 1 runs; no planner request yet.
    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Step one");
    ledger.push("Did: click \"Step one\". Screen changed.".to_owned());

    // Turn 1: the inner growing policy takes the turn.
    let _second = policy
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
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    let system = system_text(&requests[0]);
    assert_eq!(system.matches(direct::RETRY_ONCE_LINE).count(), 1);
    assert!(!system.contains(direct::DID_NOT_WORK_LINE));
    assert_eq!(
        system.replace(direct::RETRY_ONCE_LINE, direct::DID_NOT_WORK_LINE),
        direct::SYSTEM_PROMPT
    );
}

#[tokio::test]
async fn replay_with_growing_sends_the_base_prompt_when_the_option_is_off() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click", "Step two",
    )]));
    let mut policy = ReplayPolicy::new(
        Arc::clone(&planner) as Arc<dyn ChatModel>,
        ScriptedDecider::new(vec![pass(), covered()]),
        Some(recipe(
            "same",
            vec![
                recipe_step("Step one", false),
                recipe_step("Step two", false),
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

    let first = policy
        .next_step(context("same", &ledger, &frame, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Step one");
    ledger.push("Did: click \"Step one\". Screen changed.".to_owned());

    let _second = policy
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
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(system_text(&requests[0]), direct::SYSTEM_PROMPT);
}
