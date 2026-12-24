use std::sync::Arc;

use crate::{
    common::{FakeChatModel, FakeRecorder, frame},
    support::*,
};
use core_engine::{DelegateConfig, DelegatePolicy, Ledger, Policy, Step};

fn two_action_contract() -> serde_json::Value {
    contract(vec![subgoal(
        "first objective",
        "first condition",
        vec![
            contract_action("click", "first control", "", false),
            contract_action("click", "second control", "", false),
        ],
    )])
}

#[tokio::test]
async fn two_subgoals_finish_with_one_contract_and_review() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        contract(vec![
            subgoal(
                "first objective",
                "first condition",
                vec![contract_action("click", "first control", "", false)],
            ),
            subgoal(
                "second objective",
                "second condition",
                vec![contract_action(
                    "type",
                    "second field",
                    "exact words",
                    false,
                )],
            ),
        ]),
        direct_answer("done", "", "review complete"),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        decision(
            0.0,
            &[("0", 1.0), ("close_popup", 0.0), ("none", 0.0)],
            &[("v0", 1.0), ("v_close_popup", 1.0)],
            &[("w0", 1.0), ("w_close_popup", 1.0)],
        ),
        decision(1.0, &[], &[], &[]),
        decision(
            0.0,
            &[("0", 1.0), ("close_popup", 0.0), ("none", 0.0)],
            &[("v0", 1.0), ("v_close_popup", 1.0)],
            &[("w0", 1.0), ("w_close_popup", 1.0)],
        ),
        decision(1.0, &[], &[], &[]),
    ]));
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
    assert_eq!(fill_text(&second), "exact words");
    // The done answer advances immediately and asks about subgoal two in
    // the same engine step, rather than calling the planner again.
    assert_eq!(decider.requests().len(), 3);
    assert!(decider.requests()[2].state.contains("second objective"));
    let last = changed_last();
    let reviewed = policy
        .next_step(ctx(&ledger, &frame, 3, Some(&last)), &recorder)
        .await
        .unwrap();
    assert!(matches!(reviewed, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert!(escalations(&recorder).contains(&"subgoal_finished".into()));
}

#[tokio::test]
async fn an_unavailable_option_is_not_picked_despite_its_choice_probability() {
    let planner = Arc::new(FakeChatModel::from_json(vec![two_action_contract()]));
    let decider = Arc::new(ScriptedDecider::new(vec![decision(
        0.0,
        &[("0", 0.9), ("1", 0.1), ("close_popup", 0.0), ("none", 0.0)],
        &[("v0", 0.0), ("v1", 1.0), ("v_close_popup", 1.0)],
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
    assert_eq!(target(&step), "second control");
    assert!(!escalations(&recorder).contains(&"low_confidence".into()));
}

#[tokio::test]
async fn a_popup_is_closed_before_the_page_action() {
    let planner = Arc::new(FakeChatModel::from_json(vec![contract(vec![subgoal(
        "page objective",
        "page condition",
        vec![contract_action("click", "page control", "", false)],
    )])]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        decision(
            0.0,
            &[("0", 0.0), ("close_popup", 1.0), ("none", 0.0)],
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
    let ledger = Ledger::new();
    let frame = frame(0);
    let closed = policy
        .next_step(ctx(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&closed), "popup close control");
    assert_eq!(point(&closed), agent_types::NormPoint::new(0.25, 0.75));
    let last = changed_last();
    let page = policy
        .next_step(ctx(&ledger, &frame, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&page), "page control");
}

#[tokio::test]
async fn low_confidence_rescues_once_and_then_resumes() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        two_action_contract(),
        direct_answer("click", "planner rescue", ""),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        decision(
            0.0,
            &[("0", 0.4), ("1", 0.3), ("close_popup", 0.0), ("none", 0.3)],
            &[("v0", 1.0), ("v1", 1.0), ("v_close_popup", 1.0)],
            &[("w0", 1.0), ("w1", 1.0), ("w_close_popup", 1.0)],
        ),
        decision(
            0.0,
            &[("0", 0.0), ("1", 1.0), ("close_popup", 0.0), ("none", 0.0)],
            &[("v0", 1.0), ("v1", 1.0), ("v_close_popup", 1.0)],
            &[("w0", 1.0), ("w1", 1.0), ("w_close_popup", 1.0)],
        ),
    ]));
    let mut policy =
        DelegatePolicy::new(planner.clone(), decider.clone(), DelegateConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let rescued = policy
        .next_step(ctx(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&rescued), "planner rescue");
    let resumed = policy
        .next_step(ctx(&ledger, &frame, 2, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&resumed), "second control");
    assert_eq!(planner.requests().len(), 2);
    assert!(escalations(&recorder).contains(&"low_confidence".into()));
}
