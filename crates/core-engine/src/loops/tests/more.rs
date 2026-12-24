use agent_types::{Action, TraceEvent};

use super::{common::*, fakes::*};
use crate::{Ledger, policy::Policy};

#[tokio::test]
async fn scroll_to_finds_and_clicks_the_target() {
    let planner = FakePlanner::new(vec![scroll_to("Next", "down", true, false), done()]);
    let decider = FakeDecider::new(vec![
        scroll_check(0.05, 0.05, 0.1),
        scroll_check(0.95, 0.05, 0.9),
    ]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let first = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    assert!(matches!(parts(&first).0, Action::Scroll { dy: 5, .. }));
    let last = last_for(&first, 1.0);
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert!(matches!(parts(&second).0, Action::Click { .. }));
    let last = last_for(&second, 1.0);
    let third = policy
        .next_step(context(&ledger, &frame, Some(&last), 3), &recorder)
        .await
        .unwrap();
    assert!(matches!(third, crate::policy::Step::Done { .. }));
    assert!(recorder.events().iter().any(
        |event| matches!(event, TraceEvent::Escalation { reason, .. } if reason == "loop_complete")
    ));
}

#[tokio::test]
async fn a_scroll_that_changes_nothing_ends_the_loop() {
    let planner = FakePlanner::new(vec![scroll_to("Next", "down", true, false), done()]);
    let decider = FakeDecider::new(vec![scroll_check(0.05, 0.05, 0.1)]);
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
    assert_eq!(decider.requests().len(), 1);
    assert!(recorder.events().iter().any(|event| matches!(event, TraceEvent::Escalation { reason, .. } if reason == "action_changed_nothing")));
}

#[tokio::test]
async fn a_covered_target_hands_back() {
    let planner = FakePlanner::new(vec![scroll_to("Next", "down", true, false), done()]);
    let decider = FakeDecider::new(vec![scroll_check(0.95, 0.95, 0.9)]);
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
    let step = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, crate::policy::Step::Done { .. }));
    assert!(recorder.events().iter().any(
        |event| matches!(event, TraceEvent::Escalation { reason, .. } if reason == "covered")
    ));
}

#[tokio::test]
async fn a_correction_ends_the_loop() {
    let planner = FakePlanner::new(vec![
        fill_form(vec![("One", "1"), ("Two", "2")], false),
        done(),
    ]);
    let decider = FakeDecider::new(vec![fill_check(0.05, 0.05, 0.05, 0.1)]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let mut ledger = Ledger::new();
    let frame = blank_frame();
    let first = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    let last = last_for(&first, 1.0);
    ledger.push("UserUpdate: use a different field");
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert!(matches!(second, crate::policy::Step::Done { .. }));
    assert_eq!(decider.requests().len(), 1);
    assert!(recorder.events().iter().any(|event| matches!(event, TraceEvent::Escalation { reason, .. } if reason == "user_correction")));
}

#[tokio::test]
async fn a_risky_field_hands_back_without_a_decider_check() {
    let planner = FakePlanner::new(vec![
        fill_form(vec![("Send", "hello"), ("Name", "Example")], false),
        done(),
    ]);
    let decider = FakeDecider::new(vec![]);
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
    let step = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, crate::policy::Step::Done { .. }));
    assert_eq!(decider.requests().len(), 0);
    assert_eq!(planner.requests().len(), 2);
    assert!(recorder.events().iter().any(
        |event| matches!(event, TraceEvent::Escalation { reason, .. } if reason == "risky_loop")
    ));
}

#[tokio::test]
async fn ordinary_actions_use_the_direct_parser() {
    let response = click_response();
    let value = response.json.clone().unwrap();
    let expected =
        crate::direct::parse_step_value(&super::super::schema::without_loop_fields(&value))
            .unwrap();
    let planner = FakePlanner::new(vec![response]);
    let decider = FakeDecider::new(vec![]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let step = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    assert_eq!(step, expected);
    let request = &planner.requests()[0];
    let actions = request.schema.as_ref().unwrap().1["properties"]["action"]["enum"]
        .as_array()
        .unwrap();
    assert!(actions.contains(&serde_json::json!("fill_form")));
    assert!(actions.contains(&serde_json::json!("scroll_to")));
}

#[tokio::test]
async fn repeated_loop_handbacks_are_bounded() {
    let planner = FakePlanner::new(vec![
        scroll_to("Next", "down", true, false),
        scroll_to("Next", "down", true, false),
        done(),
    ]);
    let decider = FakeDecider::new(vec![
        scroll_check(0.95, 0.95, 0.9),
        scroll_check(0.95, 0.95, 0.9),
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
    assert_eq!(planner.requests().len(), 1);
    let last = last_for(&first, 0.0);
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert!(matches!(parts(&second).0, Action::Wait { ms: 0 }));
    assert_eq!(planner.requests().len(), 2);
    let last = last_for(&second, 0.0);
    let third = policy
        .next_step(context(&ledger, &frame, Some(&last), 3), &recorder)
        .await
        .unwrap();
    assert!(matches!(third, crate::policy::Step::Done { .. }));
    assert_eq!(planner.requests().len(), 3);
}

#[tokio::test]
async fn a_failed_decision_check_hands_back_and_is_recorded() {
    let planner = FakePlanner::new(vec![
        fill_form(vec![("One", "1"), ("Two", "2")], false),
        done(),
    ]);
    let decider = FakeDecider::failing();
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
    let step = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, crate::policy::Step::Done { .. }));
    let events = recorder.events();
    assert!(events.iter().any(|event| matches!(
        event,
        TraceEvent::DeciderTick { answers, .. } if answers.is_empty()
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        TraceEvent::Escalation { reason, .. } if reason == "decider_error"
    )));
}

#[tokio::test]
async fn an_unsure_decision_hands_back() {
    let planner = FakePlanner::new(vec![
        fill_form(vec![("One", "1"), ("Two", "2")], false),
        done(),
    ]);
    let decider = FakeDecider::new(vec![fill_check(0.5, 0.05, 0.05, 0.9)]);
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
    let step = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, crate::policy::Step::Done { .. }));
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Escalation { reason, .. } if reason == "unsure"
    )));
}
