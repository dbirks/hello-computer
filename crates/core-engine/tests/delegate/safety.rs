use std::sync::Arc;

use core_engine::{DelegateConfig, DelegatePolicy, Ledger, Policy};

use crate::{
    common::{FakeChatModel, FakeRecorder, frame},
    support::*,
};

#[tokio::test]
async fn a_risky_option_goes_to_the_planner() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        contract(vec![subgoal(
            "dangerous objective",
            "dangerous condition",
            vec![contract_action("click", "ordinary control", "", true)],
        )]),
        direct_answer("click", "planner review", ""),
    ]));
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
    assert_eq!(target(&step), "planner review");
    assert!(escalations(&recorder).contains(&"risky_option".into()));
    assert_eq!(planner.requests().len(), 2);
}

#[tokio::test]
async fn selecting_the_same_action_twice_goes_to_the_planner() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        contract(vec![subgoal(
            "repeat objective",
            "repeat condition",
            vec![
                contract_action("click", "first control", "", false),
                contract_action("click", "second control", "", false),
            ],
        )]),
        direct_answer("click", "planner repeat rescue", ""),
    ]));
    let choose_first = || {
        decision(
            0.0,
            &[("0", 1.0), ("1", 0.0), ("close_popup", 0.0), ("none", 0.0)],
            &[("v0", 1.0), ("v1", 1.0), ("v_close_popup", 1.0)],
            &[("w0", 1.0), ("w1", 1.0), ("w_close_popup", 1.0)],
        )
    };
    let decider = Arc::new(ScriptedDecider::new(vec![choose_first(), choose_first()]));
    let mut policy =
        DelegatePolicy::new(planner.clone(), decider.clone(), DelegateConfig::default());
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
    assert_eq!(target(&second), "planner repeat rescue");
    assert!(escalations(&recorder).contains(&"repeat_option".into()));
    assert_eq!(planner.requests().len(), 2);
}
