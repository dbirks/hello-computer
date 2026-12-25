// One-step-typing prompt tests; they use only the scripted fakes.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use agent_types::ChatModel;
use common::*;
use core_engine::{DirectPolicy, GrowingPolicy, Policy, direct};

/// The start of the "type" line, the anchor the prompt builder uses.
const TYPE_LINE_ANCHOR: &str = "- \"type\" fills a text field";

#[test]
fn the_option_off_prompt_is_byte_identical_for_both_policies() {
    let model: Arc<dyn ChatModel> = Arc::new(FakeChatModel::new(vec![]));
    let direct_policy = DirectPolicy::new(model.clone());
    assert_eq!(direct_policy.system_prompt(), direct::SYSTEM_PROMPT);
    let growing_policy = GrowingPolicy::new(model, 4);
    assert_eq!(growing_policy.system_prompt(), direct::SYSTEM_PROMPT);
}

#[test]
fn the_option_on_prompt_ends_the_type_line_for_both_policies() {
    let model: Arc<dyn ChatModel> = Arc::new(FakeChatModel::new(vec![]));
    let expected = direct::system_prompt(false, true, false);
    let direct_policy = DirectPolicy::new(model.clone()).with_one_step_typing(true);
    assert_eq!(direct_policy.system_prompt(), expected);
    let growing_policy = GrowingPolicy::new(model, 4).with_one_step_typing(true);
    assert_eq!(growing_policy.system_prompt(), expected);
    // The sentence stands once, at the end of the "type" line, and the rest
    // of the prompt is the base instructions.
    let line = expected
        .lines()
        .find(|line| line.starts_with(TYPE_LINE_ANCHOR))
        .unwrap();
    assert!(line.ends_with(direct::ONE_STEP_TYPING_TEXT));
    assert_eq!(line.matches(direct::ONE_STEP_TYPING_TEXT).count(), 1);
    assert_eq!(
        expected.replace(direct::ONE_STEP_TYPING_TEXT, ""),
        direct::SYSTEM_PROMPT
    );
}

#[test]
fn with_type_at_cursor_both_texts_keep_their_order_for_both_policies() {
    let model: Arc<dyn ChatModel> = Arc::new(FakeChatModel::new(vec![]));
    let expected = direct::system_prompt(true, true, false);
    let direct_policy = DirectPolicy::new(model.clone())
        .with_type_at_cursor(true)
        .with_one_step_typing(true);
    assert_eq!(direct_policy.system_prompt(), expected);
    // The builder order must not matter.
    let growing_policy = GrowingPolicy::new(model, 4)
        .with_one_step_typing(true)
        .with_type_at_cursor(true);
    assert_eq!(growing_policy.system_prompt(), expected);
    // The sentence ends the "type" line; the type-at-cursor paragraph
    // follows after it; removing both texts gives the base back.
    let line = expected
        .lines()
        .find(|line| line.starts_with(TYPE_LINE_ANCHOR))
        .unwrap();
    assert!(line.ends_with(direct::ONE_STEP_TYPING_TEXT));
    assert!(expected.contains(&format!(
        "{}\n{}",
        direct::ONE_STEP_TYPING_TEXT,
        direct::TYPE_AT_CURSOR_TEXT
    )));
    assert_eq!(
        expected
            .replace(&format!("\n{}", direct::TYPE_AT_CURSOR_TEXT), "")
            .replace(direct::ONE_STEP_TYPING_TEXT, ""),
        direct::SYSTEM_PROMPT
    );
}
