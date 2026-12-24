//! Unit tests: the schema and prompt shapes, the answer parsing, the end
//! thresholds, and the code checks of one queued step.

use agent_types::{ModelError, NormPoint};
use serde_json::{Value, json};

use super::{end_decision, frame, marked_screen, planner_response};
use crate::{
    ahead::{
        SYSTEM_PROMPT,
        prompt::{END_TEXT, STEPS_TEXT, build_prompt, build_schema, parse_answer, short_proof},
    },
    policy::Step,
};

/// The answer fields the direct parser requires; tests start from a full
/// answer and change one part at a time.
fn full_answer() -> Value {
    json!({
        "seen": "screen sentence",
        "progress": "",
        "action": "click",
        "target": "Name field",
        "x": 100,
        "y": 100,
        "text": "",
        "amount": 0,
        "why_risky": "",
        "risky": false
    })
}

#[test]
fn the_prompt_is_the_direct_prompt_plus_both_parts() {
    assert_eq!(
        SYSTEM_PROMPT,
        format!("{}{STEPS_TEXT}{END_TEXT}", crate::planner_instructions!())
    );
    // The extra prompt text stays under the 120-word budget.
    let words = format!("{STEPS_TEXT}{END_TEXT}").split_whitespace().count();
    assert!(words <= 120, "the extra text is {words} words");
    // The full prompt stays under the lint's token ceiling (chars / 4).
    assert!(SYSTEM_PROMPT.chars().count() / 4 < 900);
}

#[test]
fn the_prompt_variants_follow_the_switches() {
    assert_eq!(build_prompt(true, true), SYSTEM_PROMPT);
    assert_eq!(
        build_prompt(true, false),
        format!("{}{STEPS_TEXT}", crate::planner_instructions!())
    );
    assert_eq!(build_prompt(false, false), crate::planner_instructions!());
}

#[test]
fn then_and_proof_come_after_the_existing_fields() {
    let schema = build_schema(true, true);
    let keys: Vec<&str> = schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    // The first action is known as early as before: both additions sit at
    // the very end, in the order the answer fills them.
    assert_eq!(&keys[keys.len() - 2..], ["then", "proof"]);
    let required = schema["required"].as_array().unwrap();
    assert!(required.contains(&json!("then")));
    assert!(required.contains(&json!("proof")));
    // The item schema caps the list and the action kinds.
    assert_eq!(schema["properties"]["then"]["maxItems"], json!(3));
    assert_eq!(
        schema["properties"]["then"]["items"]["properties"]["action"]["enum"],
        json!(["click", "type", "hover"])
    );
    // One switch off: its field is not asked for at all.
    let steps_only = build_schema(true, false);
    assert!(steps_only["properties"].get("then").is_some());
    assert!(steps_only["properties"].get("proof").is_none());
    let end_only = build_schema(false, true);
    assert!(end_only["properties"].get("then").is_none());
    assert!(end_only["properties"].get("proof").is_some());
    let plain = build_schema(false, false);
    assert_eq!(plain, crate::direct::next_action_schema());
}

#[test]
fn parse_answer_reads_then_and_proof_and_keeps_the_first_action() {
    let mut value = full_answer();
    value["then"] = json!([
        {
            "action": "type",
            "target": "Email field",
            "x": 200,
            "y": 200,
            "text": "ana@example.com",
            "replace": true,
            "submit": false
        }
    ]);
    value["proof"] = json!("  the form is filled  ");
    let response = planner_response(value);
    let answer = parse_answer(&response, true, true).unwrap();
    assert!(matches!(answer.step, Step::Act { .. }));
    assert_eq!(answer.queue.len(), 1);
    assert_eq!(answer.proof.as_deref(), Some("the form is filled"));
}

#[test]
fn a_malformed_then_leaves_the_queue_empty_and_the_run_running() {
    // More steps than allowed.
    let mut too_many = full_answer();
    too_many["then"] = json!([
        { "action": "click", "target": "A", "x": 0, "y": 0, "text": "", "replace": false, "submit": false },
        { "action": "click", "target": "B", "x": 0, "y": 0, "text": "", "replace": false, "submit": false },
        { "action": "click", "target": "C", "x": 0, "y": 0, "text": "", "replace": false, "submit": false },
        { "action": "click", "target": "D", "x": 0, "y": 0, "text": "", "replace": false, "submit": false }
    ]);
    let answer = parse_answer(&planner_response(too_many), true, true).unwrap();
    assert!(answer.queue.is_empty());
    assert!(matches!(answer.step, Step::Act { .. }));

    // An unknown field in an item.
    let mut unknown = full_answer();
    unknown["then"] = json!([
        {
            "action": "type",
            "target": "A",
            "x": 0,
            "y": 0,
            "text": "a",
            "replace": false,
            "submit": false,
            "risky": true
        }
    ]);
    let answer = parse_answer(&planner_response(unknown), true, true).unwrap();
    assert!(answer.queue.is_empty());

    // A banned action kind.
    let mut banned = full_answer();
    banned["then"] = json!([
        { "action": "done", "target": "", "x": 0, "y": 0, "text": "", "replace": false, "submit": false }
    ]);
    let answer = parse_answer(&planner_response(banned), true, true).unwrap();
    assert!(answer.queue.is_empty());

    // A missing or null list means none.
    let mut missing = full_answer();
    missing["then"] = Value::Null;
    let answer = parse_answer(&planner_response(missing), true, true).unwrap();
    assert!(answer.queue.is_empty());
}

#[test]
fn the_queue_only_accepts_click_type_and_hover() {
    for action in [
        "double_click",
        "key",
        "scroll_down",
        "wait",
        "done",
        "ask_user",
    ] {
        let mut value = full_answer();
        value["then"] = json!([
            { "action": action, "target": "A", "x": 0, "y": 0, "text": "", "replace": false, "submit": false }
        ]);
        let answer = parse_answer(&planner_response(value), true, true).unwrap();
        assert!(answer.queue.is_empty(), "{action} must not queue");
    }
    for action in ["click", "type", "hover"] {
        let mut value = full_answer();
        value["then"] = json!([
            { "action": action, "target": "A", "x": 100, "y": 100, "text": "a", "replace": false, "submit": false }
        ]);
        let answer = parse_answer(&planner_response(value), true, true).unwrap();
        assert_eq!(answer.queue.len(), 1, "{action} must queue");
    }
}

#[test]
fn the_proof_is_cut_at_twelve_words() {
    let long = "one two three four five six seven eight nine ten eleven twelve thirteen";
    assert_eq!(short_proof(long).split_whitespace().count(), 12);
    assert_eq!(short_proof("the form is filled"), "the form is filled");
}

#[test]
fn the_end_thresholds_hold_at_the_named_values() {
    // All three at their bounds: the run ends.
    let at_bounds = end_decision(0.95, 0.10, 0.20);
    assert!(matches!(
        super::super::end::interpret(&at_bounds),
        Ok(super::super::end::Outcome::Done)
    ));
    // Each one past its bound: the planner is asked again.
    for decision in [
        end_decision(0.94, 0.0, 0.0),
        end_decision(0.99, 0.11, 0.0),
        end_decision(0.99, 0.0, 0.21),
    ] {
        assert!(matches!(
            super::super::end::interpret(&decision),
            Ok(super::super::end::Outcome::NotSeen(_))
        ));
    }
    // A missing answer is a bad response, never a guess.
    let missing = end_decision(0.99, 0.0, 0.0);
    let mut answers = missing.answers.clone();
    answers.remove("open");
    let response = agent_types::DecisionResponse {
        answers,
        usage: Default::default(),
        latency: Default::default(),
    };
    assert!(super::super::end::interpret(&response).is_err());
}

#[test]
fn the_done_message_is_one_plain_sentence() {
    let message = super::super::end::done_message("Fill the form", "the form is filled");
    assert_eq!(message, "Done: Fill the form, and the form is filled.");
}

#[test]
fn a_bad_answer_still_fails_like_the_direct_policy() {
    // The main action goes through the direct parser: a done answer with
    // no text still ends the run, and a broken action still errors.
    let mut value = full_answer();
    value["action"] = json!("done");
    let answer = parse_answer(&planner_response(value), true, true).unwrap();
    assert!(matches!(answer.step, Step::Done { .. }));

    let mut broken = full_answer();
    broken["action"] = json!("type");
    broken["text"] = json!("");
    let error = parse_answer(&planner_response(broken), true, true).unwrap_err();
    assert!(matches!(error, ModelError::BadResponse(_)), "{error}");
}

#[test]
fn the_frame_helper_makes_a_frame() {
    let image = marked_screen(&[NormPoint::new(0.5, 0.5)]);
    let frame = frame(image);
    assert_eq!(frame.image.dimensions(), (64, 64));
}
