use std::sync::Arc;

use agent_types::Action;
use core_engine::{DelegateConfig, DelegatePolicy, Ledger, Policy, Step};

use crate::{
    common::{FakeChatModel, FakeRecorder, frame},
    support::*,
};

#[tokio::test]
async fn a_scroll_option_can_run_three_times() {
    let planner = Arc::new(FakeChatModel::from_json(vec![contract(vec![subgoal(
        "objective",
        "condition",
        vec![contract_action("scroll_down", "song list", "", false)],
    )])]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        valid_first(),
        valid_first(),
        valid_first(),
    ]));
    let mut policy =
        DelegatePolicy::new(planner.clone(), decider.clone(), DelegateConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    for tick in 1..=3 {
        let last = if tick == 1 {
            None
        } else {
            Some(changed_last())
        };
        let step = policy
            .next_step(ctx(&ledger, &frame, tick, last.as_ref()), &recorder)
            .await
            .unwrap();
        assert!(matches!(
            step,
            Step::Act {
                action: Action::Scroll { dy: 5, .. },
                ..
            }
        ));
    }
    assert_eq!(decider.requests().len(), 3);
    assert!(!escalations(&recorder).contains(&"repeat_option".into()));
}

#[tokio::test]
async fn an_unreadable_line_is_skipped_when_another_line_is_readable() {
    let planner = Arc::new(FakeChatModel::from_json(vec![contract(vec![subgoal(
        "objective",
        "condition",
        vec![
            "not an action".into(),
            contract_action("click", "good control", "", false),
        ],
    )])]));
    let decider = Arc::new(ScriptedDecider::new(vec![valid_first()]));
    let config = DelegateConfig {
        max_options: 1,
        ..DelegateConfig::default()
    };
    let mut policy = DelegatePolicy::new(planner.clone(), decider.clone(), config);
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let step = policy
        .next_step(ctx(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "good control");
    let reasons = escalations(&recorder);
    assert!(reasons.contains(&"contract_line_skipped".into()));
    assert!(!reasons.contains(&"contract_error".into()));
}

#[tokio::test]
async fn any_number_of_done_subgoals_chains_on_one_screenshot() {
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
                vec![contract_action("click", "second control", "", false)],
            ),
            subgoal(
                "third objective",
                "third condition",
                vec![contract_action("click", "third control", "", false)],
            ),
        ]),
        direct_answer("done", "", "review complete"),
    ]));
    let done = || decision(1.0, &[], &[], &[]);
    let decider = Arc::new(ScriptedDecider::new(vec![done(), done(), done()]));
    let mut policy =
        DelegatePolicy::new(planner.clone(), decider.clone(), DelegateConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let step = policy
        .next_step(ctx(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(decider.requests().len(), 3);
    assert_eq!(planner.requests().len(), 2);
    assert!(!escalations(&recorder).contains(&"done_recheck_limit".into()));
}

#[test]
fn prompt_requires_immediate_completion_and_disambiguating_targets() {
    let prompt = core_engine::delegate::SYSTEM_PROMPT;
    assert!(prompt.contains("immediately after the last action"));
    assert!(prompt.contains("same name"));
    assert!(prompt.contains("each named choice its own click action"));
    assert!(prompt.contains("never guess numbers or exact wording"));
    assert!(prompt.contains("fewer subgoals are better than guessed ones"));
    assert!(!prompt.contains("wait"));
    assert!(!prompt.contains("objective"));
}
