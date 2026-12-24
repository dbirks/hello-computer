use std::sync::Arc;

use agent_types::{Action, ChatPart};
use core_engine::{DelegateConfig, DelegatePolicy, Ledger, Policy, Step};
use serde_json::json;

use crate::{
    common::{FakeChatModel, FakeRecorder, frame, text_a},
    support::*,
};

#[tokio::test]
async fn a_correction_restates_the_goal_and_replaces_the_contract() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        contract(vec![subgoal(
            "old objective",
            "old condition",
            vec![contract_action("click", "old control", "", false)],
        )]),
        json!({"goal": "corrected goal"}),
        contract(vec![subgoal(
            "new objective",
            "new condition",
            vec![contract_action("click", "new control", "", false)],
        )]),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        decision(
            0.0,
            &[("0", 1.0), ("close_popup", 0.0), ("none", 0.0)],
            &[("v0", 1.0), ("v_close_popup", 1.0)],
            &[("w0", 1.0), ("w_close_popup", 1.0)],
        ),
        decision(
            0.0,
            &[("0", 1.0), ("close_popup", 0.0), ("none", 0.0)],
            &[("v0", 1.0), ("v_close_popup", 1.0)],
            &[("w0", 1.0), ("w_close_popup", 1.0)],
        ),
    ]));
    let mut policy =
        DelegatePolicy::new(planner.clone(), decider.clone(), DelegateConfig::default());
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frame = frame(0);
    policy
        .next_step(ctx(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    ledger.push("UserUpdate: use the new control");
    let last = changed_last();
    let step = policy
        .next_step(ctx(&ledger, &frame, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "new control");
    let requests = planner.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[1].turns.iter().all(|turn| {
        turn.parts
            .iter()
            .all(|part| !matches!(part, ChatPart::Image(_)))
    }));
    assert!(text_a(&requests[2]).contains("Goal now: corrected goal"));
    assert!(text_a(&requests[2]).contains("UserUpdate: use the new control"));
    assert!(escalations(&recorder).contains(&"user_correction".into()));
}

#[tokio::test]
async fn wait_is_skipped_and_an_unusable_contract_uses_direct() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        contract(vec![subgoal(
            "wait objective",
            "wait condition",
            vec![contract_action("wait", "page", "", false)],
        )]),
        direct_answer("click", "direct fallback", ""),
    ]));
    let decider = Arc::new(ScriptedDecider::new(Vec::new()));
    let mut policy =
        DelegatePolicy::new(planner.clone(), decider.clone(), DelegateConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let step = policy
        .next_step(ctx(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "direct fallback");
    assert!(decider.requests().is_empty());
    let reasons = escalations(&recorder);
    assert!(reasons.contains(&"contract_line_skipped".into()));
    assert!(reasons.contains(&"contract_error".into()));
}

#[tokio::test]
async fn delegated_text_replace_and_submit_come_from_the_contract() {
    let action =
        contract_action_flags("fill", "message field", "Exact text 123", false, true, true);
    let planner = Arc::new(FakeChatModel::from_json(vec![contract(vec![subgoal(
        "write a message",
        "message is visible",
        vec![action],
    )])]));
    let decider = Arc::new(ScriptedDecider::new(vec![decision(
        0.0,
        &[("0", 1.0), ("close_popup", 0.0), ("none", 0.0)],
        &[("v0", 1.0), ("v_close_popup", 1.0)],
        &[("w0", 1.0), ("w_close_popup", 1.0)],
    )]));
    let mut policy =
        DelegatePolicy::new(planner.clone(), decider.clone(), DelegateConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let step = policy
        .next_step(ctx(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    let Step::Act {
        action:
            Action::Fill {
                text,
                replace,
                submit,
                ..
            },
        ..
    } = step
    else {
        panic!("expected a fill")
    };
    assert_eq!(text, "Exact text 123");
    assert!(replace);
    assert!(submit);
    let requests = planner.requests();
    let schema = requests[0].schema.as_ref().unwrap().1.clone();
    let subgoal_schema = &schema["properties"]["subgoals"]["items"];
    assert!(subgoal_schema["properties"].get("objective").is_none());
    assert_eq!(
        subgoal_schema["properties"]["do"]["items"]["type"].as_str(),
        Some("string")
    );
}
