use agent_types::{Action, ChatRequest, TraceEvent};

use super::{common::*, fakes::*};
use crate::{Ledger, policy::Policy};

fn offered(request: &ChatRequest) -> Vec<String> {
    request.schema.as_ref().unwrap().1["properties"]["action"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn valen_gets_an_explicit_field_noun() {
    let planner = FakePlanner::new(vec![fill_form(vec![("Email", "a"), ("Name", "b")], false)]);
    let decider = FakeDecider::new(vec![fill_check(0.95, 0.05, 0.05, 0.9)]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let step = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    assert!(matches!(parts(&step).0, Action::Fill { .. }));
    let requests = decider.requests();
    assert!(requests[0].state.contains("Email field"));
    assert!(
        requests[0]
            .questions
            .iter()
            .all(|question| question.instructions.contains("Email field"))
    );
}

#[tokio::test]
async fn a_failed_start_immediately_forces_a_normal_action() {
    let planner = FakePlanner::new(vec![
        fill_form(vec![("Email", "a"), ("Name", "b")], false),
        done(),
    ]);
    let decider = FakeDecider::new(vec![fill_check(0.95, 0.05, 0.05, 0.2)]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let step = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, crate::policy::Step::Done { .. }));
    let requests = planner.requests();
    assert_eq!(requests.len(), 2);
    let actions = offered(&requests[1]);
    assert!(!actions.contains(&"fill_form".into()));
    assert!(!actions.contains(&"scroll_to".into()));
    assert!(
        format!("{:?}", requests[1])
            .contains("fill_form stopped: could not locate Email field; take a normal action")
    );
}

#[tokio::test]
async fn a_failed_loop_is_hidden_for_three_turns() {
    let planner = FakePlanner::new(vec![
        scroll_to("Next", "down", true, false),
        done(),
        done(),
        done(),
        done(),
        done(),
    ]);
    let decider = FakeDecider::new(vec![scroll_check(0.95, 0.95, 0.9)]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    for tick in 1..=5 {
        let step = policy
            .next_step(context(&ledger, &frame, None, tick), &recorder)
            .await
            .unwrap();
        assert!(matches!(step, crate::policy::Step::Done { .. }));
    }
    let requests = planner.requests();
    assert_eq!(requests.len(), 6);
    for request in &requests[2..=4] {
        let actions = offered(request);
        assert!(actions.contains(&"fill_form".into()));
        assert!(!actions.contains(&"scroll_to".into()));
        assert!(!format!("{:?}", request).contains("scroll_to"));
    }
    assert!(offered(&requests[5]).contains(&"scroll_to".into()));
    assert!(format!("{:?}", requests[5]).contains("scroll_to"));
}

#[tokio::test]
async fn strong_fill_visibility_uses_the_soft_location_limit() {
    let planner = FakePlanner::new(vec![fill_form(vec![("Email", "a"), ("Name", "b")], false)]);
    let decider = FakeDecider::new(vec![fill_check(0.95, 0.05, 0.05, 0.50)]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let ledger = Ledger::new();
    let frame = blank_frame();
    let step = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    assert!(matches!(parts(&step).0, Action::Fill { .. }));

    let planner = FakePlanner::new(vec![scroll_to("Next", "down", true, false), done()]);
    let decider = FakeDecider::new(vec![scroll_check(0.95, 0.05, 0.50)]);
    let recorder = FakeRecorder::default();
    let mut policy = make_policy(&planner, &decider);
    let step = policy
        .next_step(context(&ledger, &frame, None, 1), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, crate::policy::Step::Done { .. }));
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Escalation { reason, .. } if reason == "unsure"
    )));
}

#[tokio::test]
async fn the_next_field_checks_the_previous_fields_text() {
    let planner = FakePlanner::new(vec![
        fill_form(vec![("Email", "a"), ("Name", "b")], false),
        done(),
    ]);
    let mut second_check = fill_check(0.95, 0.05, 0.05, 0.9);
    second_check.answers.insert("previous".into(), yes(0.10));
    let decider = FakeDecider::new(vec![fill_check(0.95, 0.05, 0.05, 0.9), second_check]);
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
    assert!(matches!(second, crate::policy::Step::Done { .. }));
    let requests = decider.requests();
    assert!(requests[1].questions.iter().any(|question| {
        question.name == "previous" && question.instructions.contains("Email field")
    }));
    assert!(recorder.events().iter().any(|event| matches!(
        event,
        TraceEvent::Escalation { reason, .. } if reason == "previous_text"
    )));
}
