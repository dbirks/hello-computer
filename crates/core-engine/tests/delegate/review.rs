use std::sync::Arc;

use agent_types::DecisionResponse;
use core_engine::{DelegateConfig, DelegatePolicy, Ledger, Policy};

use crate::{
    common::{FakeChatModel, FakeRecorder, frame},
    support::*,
};

fn low_confidence() -> DecisionResponse {
    decision(
        0.0,
        &[("0", 0.4), ("1", 0.3), ("close_popup", 0.0), ("none", 0.3)],
        &[("v0", 1.0), ("v1", 1.0), ("v_close_popup", 1.0)],
        &[("w0", 1.0), ("w1", 1.0), ("w_close_popup", 1.0)],
    )
}

fn choose_second() -> DecisionResponse {
    decision(
        0.0,
        &[("0", 0.0), ("1", 1.0), ("close_popup", 0.0), ("none", 0.0)],
        &[("v0", 1.0), ("v1", 1.0), ("v_close_popup", 1.0)],
        &[("w0", 1.0), ("w1", 1.0), ("w_close_popup", 1.0)],
    )
}

fn none_choice() -> DecisionResponse {
    decision(
        0.0,
        &[("0", 0.0), ("close_popup", 0.0), ("none", 1.0)],
        &[("v0", 1.0), ("v_close_popup", 1.0)],
        &[("w0", 1.0), ("w_close_popup", 1.0)],
    )
}

fn two_actions() -> serde_json::Value {
    contract(vec![subgoal(
        "objective",
        "condition",
        vec![
            contract_action("click", "first control", "", false),
            contract_action("click", "second control", "", false),
        ],
    )])
}

#[tokio::test]
async fn three_rescues_are_allowed_before_a_new_contract() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        two_actions(),
        direct_answer("click", "rescue one", ""),
        direct_answer("click", "rescue two", ""),
        direct_answer("click", "rescue three", ""),
        contract(vec![subgoal(
            "fresh objective",
            "fresh condition",
            vec![contract_action("click", "fresh control", "", false)],
        )]),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        low_confidence(),
        low_confidence(),
        low_confidence(),
        low_confidence(),
        valid_first(),
    ]));
    let mut policy =
        DelegatePolicy::new(planner.clone(), decider.clone(), DelegateConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);

    for (tick, expected) in [(1, "rescue one"), (2, "rescue two"), (3, "rescue three")] {
        let step = policy
            .next_step(ctx(&ledger, &frame, tick, None), &recorder)
            .await
            .unwrap();
        assert_eq!(target(&step), expected);
        assert_eq!(planner.requests().len(), tick as usize + 1);
    }
    let step = policy
        .next_step(ctx(&ledger, &frame, 4, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "fresh control");
    assert_eq!(planner.requests().len(), 5);
    assert_eq!(
        escalations(&recorder)
            .iter()
            .filter(|reason| *reason == "new_contract")
            .count(),
        2
    );
}

#[tokio::test]
async fn exhausted_subgoal_advances_on_the_same_screenshot() {
    let planner = Arc::new(FakeChatModel::from_json(vec![contract(vec![
        subgoal(
            "first objective",
            "first condition",
            vec![contract_action("click", "first control", "", false)],
        ),
        subgoal(
            "second objective",
            "second condition",
            vec![contract_action("click", "second control", "", false)],
        ),
    ])]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        valid_first(),
        none_choice(),
        valid_first(),
    ]));
    let mut policy =
        DelegatePolicy::new(planner.clone(), decider.clone(), DelegateConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    policy
        .next_step(ctx(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    let last = changed_last();
    let step = policy
        .next_step(ctx(&ledger, &frame, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "second control");
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 3);
    let reasons = escalations(&recorder);
    assert!(reasons.contains(&"subgoal_exhausted".into()));
    assert_eq!(
        reasons
            .iter()
            .filter(|reason| *reason == "new_contract")
            .count(),
        1
    );
}

#[tokio::test]
async fn exhausted_last_subgoal_goes_to_review_without_replanning() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        contract(vec![subgoal(
            "objective",
            "condition",
            vec![contract_action("click", "first control", "", false)],
        )]),
        direct_answer("done", "", "review complete"),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![valid_first(), none_choice()]));
    let mut policy =
        DelegatePolicy::new(planner.clone(), decider.clone(), DelegateConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    policy
        .next_step(ctx(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    let last = changed_last();
    let step = policy
        .next_step(ctx(&ledger, &frame, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, core_engine::Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert_eq!(
        escalations(&recorder)
            .iter()
            .filter(|reason| *reason == "new_contract")
            .count(),
        1
    );
}

#[tokio::test]
async fn planner_action_finishes_a_fuzzy_matching_option() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        contract(vec![subgoal(
            "objective",
            "condition",
            vec![
                contract_action("click", "Search in the left sidebar", "", false),
                contract_action("click", "other control", "", false),
            ],
        )]),
        direct_answer("double_click", "Search left sidebar", ""),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        low_confidence(),
        choose_second(),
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
    assert_eq!(target(&rescued), "Search left sidebar");
    let step = policy
        .next_step(ctx(&ledger, &frame, 2, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "other control");
    let options = next_option_keys(&decider.requests()[1]);
    assert!(!options.contains(&"0".into()));
    assert!(options.contains(&"1".into()));
}
