use std::sync::Arc;

use agent_types::DecisionResponse;
use core_engine::{DelegateConfig, DelegatePolicy, Ledger, Policy, Step};

use crate::{
    common::{FakeChatModel, FakeRecorder, frame},
    support::*,
};

fn two_actions() -> serde_json::Value {
    contract(vec![subgoal(
        "rescue objective",
        "rescue condition",
        vec![
            contract_action("click", "first control", "", false),
            contract_action("click", "second control", "", false),
        ],
    )])
}

fn low_confidence() -> DecisionResponse {
    decision(
        0.0,
        &[("0", 0.4), ("1", 0.3), ("close_popup", 0.0), ("none", 0.3)],
        &[("v0", 1.0), ("v1", 1.0), ("v_close_popup", 1.0)],
        &[("w0", 1.0), ("w1", 1.0), ("w_close_popup", 1.0)],
    )
}

#[tokio::test]
async fn none_wins_and_returns_control_to_the_planner() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        two_actions(),
        direct_answer("click", "planner none rescue", ""),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![decision(
        0.0,
        &[("0", 0.0), ("1", 0.0), ("close_popup", 0.0), ("none", 1.0)],
        &[("v0", 1.0), ("v1", 1.0), ("v_close_popup", 1.0)],
        &[("w0", 1.0), ("w1", 1.0), ("w_close_popup", 1.0)],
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
    assert_eq!(target(&step), "planner none rescue");
    assert!(escalations(&recorder).contains(&"none".into()));
}

#[tokio::test]
async fn the_action_limit_rescues_before_another_delegated_action() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        two_actions(),
        direct_answer("click", "planner action limit", ""),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![valid_first()]));
    let config = DelegateConfig {
        max_actions: 1,
        ..DelegateConfig::default()
    };
    let mut policy = DelegatePolicy::new(planner.clone(), decider.clone(), config);
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let first = policy
        .next_step(ctx(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "first control");
    let last = changed_last();
    let second = policy
        .next_step(ctx(&ledger, &frame, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&second), "planner action limit");
    assert_eq!(decider.requests().len(), 1);
    assert!(escalations(&recorder).contains(&"subgoal_action_limit".into()));
}

#[tokio::test]
async fn the_contract_limit_leaves_direct_policy_in_control() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        two_actions(),
        direct_answer("click", "first rescue", ""),
        direct_answer("click", "direct to end", ""),
        direct_answer("done", "", "direct review"),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        low_confidence(),
        low_confidence(),
    ]));
    let config = DelegateConfig {
        max_contracts: 1,
        max_consecutive_rescues: 1,
        ..DelegateConfig::default()
    };
    let mut policy = DelegatePolicy::new(planner.clone(), decider.clone(), config);
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    policy
        .next_step(ctx(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    let second = policy
        .next_step(ctx(&ledger, &frame, 2, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&second), "direct to end");
    let third = policy
        .next_step(ctx(&ledger, &frame, 3, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(third, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 4);
    assert_eq!(decider.requests().len(), 2);
    assert_eq!(
        escalations(&recorder)
            .iter()
            .filter(|reason| *reason == "new_contract")
            .count(),
        1
    );
}
