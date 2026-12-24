//! The announced end: the proof seen, the proof doubted, the two switches
//! each alone, and a `then` the run must never fail over.

use std::sync::Arc;

use agent_types::{NormPoint, TraceEvent};
use serde_json::json;

use super::{
    GOAL, context, end_decision,
    fakes::{FakeDecider, FakePlanner, FakeRecorder},
    frame, last_for, marked_screen, marks, planner_answer, queued,
};
use crate::{
    AheadConfig, AheadPolicy, Ledger,
    policy::{Policy, Step},
};

#[tokio::test]
async fn the_announced_end_ends_the_run_without_a_second_planner_call() {
    let planner = FakePlanner::new(vec![planner_answer(
        "type",
        "Note field",
        300,
        300,
        "hello",
        json!([]),
        "the confirmation message is visible",
    )]);
    let decider = FakeDecider::new(vec![end_decision(0.99, 0.0, 0.05)]);
    let mut policy = AheadPolicy::new(
        planner.clone(),
        Some(decider.clone()),
        AheadConfig {
            steps: true,
            end: true,
        },
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let screen = marked_screen(&[NormPoint::new(0.3, 0.3)]);
    let first = frame(screen.clone());

    // The answer carries a proof and no queue: the end is checked next
    // turn, after the step ran and the screen settled.
    let step = policy
        .next_step(context(&ledger, &first, None, 0), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }));

    let second = frame(screen);
    let typed = last_for(&step, 0.5);
    let step = policy
        .next_step(context(&ledger, &second, Some(&typed), 1), &recorder)
        .await
        .unwrap();
    let Step::Done { message } = &step else {
        panic!("expected done, got {step:?}");
    };
    assert!(message.contains(GOAL), "{message}");
    assert!(
        message.contains("the confirmation message is visible"),
        "{message}"
    );
    // One planner call and one decision-model call for the whole run.
    assert_eq!(planner.planner_requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
    assert_eq!(recorder.escalations(), vec!["end_seen".to_owned()]);
    // The decider saw the goal and the settled picture, and the check is
    // traced like every other decider call.
    let request = &decider.requests()[0];
    assert!(request.state.contains(GOAL), "{}", request.state);
    assert!(Arc::ptr_eq(&request.image, &second.image));
    assert!(
        recorder
            .events()
            .iter()
            .any(|event| matches!(event, TraceEvent::DeciderTick { .. }))
    );
}

#[tokio::test]
async fn a_doubtful_end_goes_back_to_the_planner() {
    for (proof, failed, open, numbers) in [
        (0.94, 0.0, 0.0, "proof 0.94, failed 0.00, open 0.00"),
        (0.99, 0.2, 0.0, "proof 0.99, failed 0.20, open 0.00"),
        (0.99, 0.0, 0.3, "proof 0.99, failed 0.00, open 0.30"),
    ] {
        let planner = FakePlanner::new(vec![
            planner_answer(
                "type",
                "Note field",
                300,
                300,
                "hello",
                json!([]),
                "the confirmation message is visible",
            ),
            planner_answer("click", "Retry", 500, 500, "", json!([]), ""),
        ]);
        let decider = FakeDecider::new(vec![end_decision(proof, failed, open)]);
        let mut policy = AheadPolicy::new(
            planner.clone(),
            Some(decider.clone()),
            AheadConfig {
                steps: true,
                end: true,
            },
        );
        let recorder = FakeRecorder::default();
        let ledger = Ledger::new();
        let screen = marked_screen(&[NormPoint::new(0.3, 0.3)]);
        let first = frame(screen.clone());
        let step = policy
            .next_step(context(&ledger, &first, None, 0), &recorder)
            .await
            .unwrap();
        let second = frame(screen);
        let typed = last_for(&step, 0.5);
        let step = policy
            .next_step(context(&ledger, &second, Some(&typed), 1), &recorder)
            .await
            .unwrap();
        // Not done: the planner is asked again on the same turn.
        let Step::Act { target, .. } = &step else {
            panic!("expected an action, got {step:?}");
        };
        assert_eq!(target, "Retry");
        assert_eq!(decider.requests().len(), 1);
        assert_eq!(planner.planner_requests().len(), 2);
        assert_eq!(
            recorder.escalations(),
            vec![format!("end_not_seen ({numbers})")]
        );
    }
}

#[tokio::test]
async fn each_part_switches_off_alone() {
    // Part A off: the queued steps are ignored, every turn calls the
    // planner, and neither part reaches the prompt.
    let planner = FakePlanner::new(vec![
        planner_answer(
            "click",
            "Name field",
            100,
            100,
            "",
            json!([queued("type", "Email field", 200, 200, "ana@example.com")]),
            "the form is filled",
        ),
        planner_answer("click", "Next", 500, 500, "", json!([]), ""),
    ]);
    let decider = FakeDecider::new(vec![end_decision(0.99, 0.0, 0.0)]);
    let mut policy = AheadPolicy::new(
        planner.clone(),
        Some(decider.clone()),
        AheadConfig {
            steps: false,
            end: false,
        },
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let screen = marked_screen(&marks());
    let first = frame(screen.clone());
    let step = policy
        .next_step(context(&ledger, &first, None, 0), &recorder)
        .await
        .unwrap();
    let click = last_for(&step, 0.5);
    let second = frame(screen.clone());
    let step = policy
        .next_step(context(&ledger, &second, Some(&click), 1), &recorder)
        .await
        .unwrap();
    let Step::Act { target, .. } = &step else {
        panic!("expected an action, got {step:?}");
    };
    assert_eq!(target, "Next");
    assert_eq!(planner.planner_requests().len(), 2);
    assert!(decider.requests().is_empty());
    assert!(recorder.escalations().is_empty());
    assert!(!policy.system_prompt().contains("`then`"));
    assert!(!policy.system_prompt().contains("`proof`"));

    // Part B off with a decider present: the proof is ignored and the
    // decider is never asked.
    let planner = FakePlanner::new(vec![
        planner_answer(
            "click",
            "Name field",
            100,
            100,
            "",
            json!([]),
            "the form is filled",
        ),
        planner_answer("click", "Next", 500, 500, "", json!([]), ""),
    ]);
    let decider = FakeDecider::new(vec![end_decision(0.99, 0.0, 0.0)]);
    let mut policy = AheadPolicy::new(
        planner.clone(),
        Some(decider.clone()),
        AheadConfig {
            steps: true,
            end: false,
        },
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let first = frame(screen.clone());
    let step = policy
        .next_step(context(&ledger, &first, None, 0), &recorder)
        .await
        .unwrap();
    let click = last_for(&step, 0.5);
    let second = frame(screen);
    let step = policy
        .next_step(context(&ledger, &second, Some(&click), 1), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }));
    assert_eq!(planner.planner_requests().len(), 2);
    assert!(decider.requests().is_empty());
    assert!(policy.system_prompt().contains("`then`"));
    assert!(!policy.system_prompt().contains("`proof`"));
}

#[tokio::test]
async fn a_malformed_then_never_fails_the_run() {
    // Four steps: more than the answer may carry.
    let four = json!([
        queued("type", "A", 200, 200, "a"),
        queued("type", "B", 300, 300, "b"),
        queued("type", "C", 400, 400, "c"),
        queued("type", "D", 500, 500, "d"),
    ]);
    // An unknown field in an item.
    let mut unknown = queued("type", "A", 200, 200, "a");
    unknown
        .as_object_mut()
        .unwrap()
        .insert("risky".into(), json!(true));

    for then in [four, json!([unknown])] {
        let planner = FakePlanner::new(vec![
            planner_answer("click", "Name field", 100, 100, "", then, ""),
            planner_answer("click", "Next", 500, 500, "", json!([]), ""),
        ]);
        let mut policy = AheadPolicy::new(
            planner.clone(),
            None,
            AheadConfig {
                steps: true,
                end: false,
            },
        );
        let recorder = FakeRecorder::default();
        let ledger = Ledger::new();
        let screen = marked_screen(&marks());
        let first = frame(screen.clone());
        // The first action runs; the run does not fail over the queue.
        let step = policy
            .next_step(context(&ledger, &first, None, 0), &recorder)
            .await
            .unwrap();
        let Step::Act { target, .. } = &step else {
            panic!("expected an action, got {step:?}");
        };
        assert_eq!(target, "Name field");
        let click = last_for(&step, 0.5);
        let second = frame(screen);
        let step = policy
            .next_step(context(&ledger, &second, Some(&click), 1), &recorder)
            .await
            .unwrap();
        let Step::Act { target, .. } = &step else {
            panic!("expected an action, got {step:?}");
        };
        assert_eq!(target, "Next");
        assert_eq!(planner.planner_requests().len(), 2);
        // The list was dropped at parse time: nothing to escalate.
        assert!(recorder.escalations().is_empty());
    }
}

#[tokio::test]
async fn an_end_is_not_checked_when_its_step_never_ran() {
    let planner = FakePlanner::new(vec![
        planner_answer("click", "Send", 300, 300, "", json!([]), "message sent"),
        planner_answer("click", "Send", 300, 300, "", json!([]), "message sent"),
    ]);
    let decider = FakeDecider::new(vec![end_decision(0.99, 0.0, 0.0)]);
    let config = AheadConfig::default();
    let mut policy = AheadPolicy::new(planner.clone(), Some(decider.clone()), config);
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let screen = frame(marked_screen(&[NormPoint::new(0.3, 0.3)]));
    // The user refused the click, so there is still no last action.
    for tick in 0..2 {
        let step = policy
            .next_step(context(&ledger, &screen, None, tick), &recorder)
            .await
            .unwrap();
        assert!(matches!(step, Step::Act { .. }));
    }
    assert_eq!(decider.requests().len(), 0);
    assert_eq!(planner.planner_requests().len(), 2);
}
