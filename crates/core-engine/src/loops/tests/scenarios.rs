use agent_types::{Action, TraceEvent};

use super::{common::*, fakes::*};
use crate::{Ledger, policy::Policy};

#[tokio::test]
async fn four_fields_use_one_planner_call() {
    let planner = FakePlanner::new(vec![
        fill_form(
            vec![("One", "1"), ("Two", "2"), ("Three", "3"), ("Four", "4")],
            false,
        ),
        done(),
    ]);
    let decider = FakeDecider::new(vec![
        fill_check(0.95, 0.05, 0.05, 0.9),
        fill_check(0.95, 0.05, 0.05, 0.9),
        fill_check(0.95, 0.05, 0.05, 0.9),
        fill_check(0.95, 0.05, 0.05, 0.9),
    ]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let mut previous = None;
    for tick in 1..=4 {
        let step = policy
            .next_step(context(&ledger, &frame, previous.as_ref(), tick), &recorder)
            .await
            .unwrap();
        let (action, _, _) = parts(&step);
        assert!(matches!(
            action,
            Action::Fill {
                replace: true,
                submit: false,
                ..
            }
        ));
        // Text edits can be smaller than the engine's general progress
        // threshold and still count as progress for a form loop.
        previous = Some(last_for(&step, 0.0002));
    }
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 4);
}

#[tokio::test]
async fn an_already_correct_field_is_skipped() {
    let planner = FakePlanner::new(vec![fill_form(vec![("One", "1"), ("Two", "2")], false)]);
    let decider = FakeDecider::new(vec![
        fill_check(0.95, 0.05, 0.95, 0.9),
        fill_check(0.95, 0.05, 0.05, 0.9),
    ]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let first = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    assert!(matches!(parts(&first).0, Action::Wait { ms: 0 }));
    let last = last_for(&first, 0.0);
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert!(matches!(parts(&second).0, Action::Fill { .. }));
    assert_eq!(planner.requests().len(), 1);
}

#[tokio::test]
async fn a_field_below_the_fold_is_reached_by_scrolling() {
    let planner = FakePlanner::new(vec![fill_form(vec![("One", "1"), ("Two", "2")], false)]);
    let decider = FakeDecider::new(vec![
        fill_check(0.05, 0.05, 0.05, 0.1),
        fill_check(0.95, 0.05, 0.05, 0.9),
    ]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let first = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    assert!(matches!(parts(&first).0, Action::Scroll { dy: 3, .. }));
    let last = last_for(&first, 1.0);
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert!(matches!(parts(&second).0, Action::Fill { .. }));
}

#[tokio::test]
async fn a_field_that_is_never_found_hands_back_with_history() {
    let planner = FakePlanner::new(vec![
        fill_form(vec![("First", "1"), ("Second", "2")], false),
        done(),
    ]);
    let decider = FakeDecider::new(vec![
        fill_check(0.05, 0.05, 0.05, 0.1),
        fill_check(0.05, 0.05, 0.05, 0.1),
        fill_check(0.05, 0.05, 0.05, 0.1),
    ]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let first = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    let last = last_for(&first, 1.0);
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    let last = last_for(&second, 1.0);
    let third = policy
        .next_step(context(&ledger, &frame, Some(&last), 3), &recorder)
        .await
        .unwrap();
    assert!(matches!(third, crate::policy::Step::Done { .. }));
    let events = recorder.events();
    assert!(events.iter().any(
        |event| matches!(event, TraceEvent::Escalation { reason, .. } if reason == "not_found")
    ));
    assert!(events.iter().any(|event| matches!(event, TraceEvent::Notice { text } if text.contains("could not find First"))));
    assert_eq!(planner.requests().len(), 2);
    assert!(format!("{:?}", planner.requests()[1]).contains("could not find First"));
}

#[tokio::test]
async fn an_unchanged_fill_is_not_counted() {
    let planner = FakePlanner::new(vec![
        fill_form(vec![("One", "1"), ("Two", "2")], false),
        done(),
    ]);
    let decider = FakeDecider::new(vec![fill_check(0.95, 0.05, 0.05, 0.9)]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let first = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    let last = last_for(&first, 0.0);
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert!(matches!(second, crate::policy::Step::Done { .. }));
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Notice { text } if text.contains("Filled 0 of 2 fields")
    )));
}

#[tokio::test]
async fn the_last_fill_is_counted_before_the_planner_looks_again() {
    let planner = FakePlanner::new(vec![
        fill_form(vec![("One", "1"), ("Two", "2")], false),
        done(),
    ]);
    let decider = FakeDecider::new(vec![
        fill_check(0.95, 0.05, 0.05, 0.9),
        fill_check(0.95, 0.05, 0.05, 0.9),
    ]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let first = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    let last = last_for(&first, 0.0002);
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    let last = last_for(&second, 0.0002);
    let third = policy
        .next_step(context(&ledger, &frame, Some(&last), 3), &recorder)
        .await
        .unwrap();
    assert!(matches!(third, crate::policy::Step::Done { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Notice { text } if text.contains("Filled 2 of 2 fields")
    )));
}

#[tokio::test]
async fn a_later_risky_field_hands_back_after_safe_fields() {
    let planner = FakePlanner::new(vec![
        fill_form(vec![("One", "1"), ("Send", "hello")], false),
        done(),
    ]);
    let decider = FakeDecider::new(vec![fill_check(0.95, 0.05, 0.05, 0.9)]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let first = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    assert!(matches!(parts(&first).0, Action::Fill { .. }));
    let last = last_for(&first, 0.0002);
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert!(matches!(second, crate::policy::Step::Done { .. }));
    assert_eq!(decider.requests().len(), 1);
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Escalation { reason, .. } if reason == "risky_loop"
    )));
}
