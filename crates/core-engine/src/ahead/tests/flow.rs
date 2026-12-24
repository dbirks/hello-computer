//! The scenario tests of part A: one planner call feeding a form, and the
//! code checks that run the queued steps or fall back to the planner.

use std::sync::Arc;

use agent_types::{Action, NormPoint};
use serde_json::json;

use super::{
    action_of, context, cover_spot,
    fakes::{FakePlanner, FakeRecorder},
    frame, last_for, marked_screen, marks, planner_answer, queued,
};
use crate::{
    AheadConfig, AheadPolicy, Ledger,
    policy::{Policy, Step},
};

#[tokio::test]
async fn a_form_of_three_fields_runs_on_one_planner_call() {
    let planner = FakePlanner::new(vec![planner_answer(
        "click",
        "Name field",
        100,
        100,
        "",
        json!([
            queued("type", "Email field", 200, 200, "ana@example.com"),
            queued("type", "Note field", 300, 300, "hello"),
        ]),
        "",
    )]);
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

    // Turn 1: the planner answers with the click and the two queued types.
    let first = frame(screen.clone());
    let step = policy
        .next_step(context(&ledger, &first, None, 0), &recorder)
        .await
        .unwrap();
    assert_eq!(planner.planner_requests().len(), 1);
    let click = last_for(&step, 0.5);
    assert_eq!(click.target, "Name field");

    // Turn 2: the click ran and changed the screen, so the first queued
    // step runs without a planner call.
    let second = frame(screen.clone());
    let step = policy
        .next_step(context(&ledger, &second, Some(&click), 1), &recorder)
        .await
        .unwrap();
    let Step::Act {
        action,
        target,
        note,
        ..
    } = &step
    else {
        panic!("expected an action, got {step:?}");
    };
    assert_eq!(target, "Email field");
    match action {
        Action::Fill {
            text,
            replace,
            submit,
            ..
        } => {
            assert_eq!(text, "ana@example.com");
            assert!(*replace);
            assert!(!*submit);
        }
        other => panic!("wrong action: {other:?}"),
    }
    assert_eq!(note.as_deref(), Some("Queued step 1 of 2."));

    // Turn 3: the second queued step runs the same way, and the whole
    // form still took one planner call.
    let fill = last_for(&step, 0.5);
    let third = frame(screen);
    let step = policy
        .next_step(context(&ledger, &third, Some(&fill), 2), &recorder)
        .await
        .unwrap();
    assert_eq!(planner.planner_requests().len(), 1);
    assert_eq!(
        recorder.escalations(),
        vec!["ahead_used".to_owned(), "ahead_used".to_owned()]
    );
    match action_of(&step) {
        Action::Fill { text, .. } => assert_eq!(text, "hello"),
        other => panic!("wrong action: {other:?}"),
    }
}

#[tokio::test]
async fn a_changed_spot_drops_the_queue_and_the_planner_looks_again() {
    let planner = FakePlanner::new(vec![
        planner_answer(
            "click",
            "Name field",
            100,
            100,
            "",
            json!([queued("type", "Email field", 200, 200, "ana@example.com")]),
            "",
        ),
        planner_answer("click", "Close popup", 500, 500, "", json!([]), ""),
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
    let first = frame(marked_screen(&marks()));

    let step = policy
        .next_step(context(&ledger, &first, None, 0), &recorder)
        .await
        .unwrap();
    let click = last_for(&step, 0.5);

    // A popup opened over the queued point between the two turns.
    let mut changed_pixels = first.image.as_ref().clone();
    cover_spot(&mut changed_pixels, NormPoint::new(0.2, 0.2));
    let second = frame(changed_pixels);

    let step = policy
        .next_step(context(&ledger, &second, Some(&click), 1), &recorder)
        .await
        .unwrap();
    let Step::Act { target, .. } = &step else {
        panic!("expected an action, got {step:?}");
    };
    assert_eq!(target, "Close popup");
    assert_eq!(planner.planner_requests().len(), 2);
    assert_eq!(
        recorder.escalations(),
        vec!["ahead_dropped (spot_changed)".to_owned()]
    );
    // The planner was asked with the new picture, not the old one.
    let old = planner.request_image(0);
    let new = planner.request_image(1);
    assert!(!Arc::ptr_eq(&old, &new));
}

#[tokio::test]
async fn a_one_coloured_spot_drops_the_queue() {
    // The queued point sits on an empty area of the screen.
    let planner = FakePlanner::new(vec![
        planner_answer(
            "click",
            "Name field",
            100,
            100,
            "",
            json!([queued("type", "Email field", 200, 200, "ana@example.com")]),
            "",
        ),
        planner_answer("click", "Try again", 500, 500, "", json!([]), ""),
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
    let screen = marked_screen(&[NormPoint::new(0.1, 0.1)]);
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
    let Step::Act { target, .. } = &step else {
        panic!("expected an action, got {step:?}");
    };
    assert_eq!(target, "Try again");
    assert_eq!(
        recorder.escalations(),
        vec!["ahead_dropped (spot_blank)".to_owned()]
    );
}

#[tokio::test]
async fn a_risky_queued_step_never_runs() {
    let planner = FakePlanner::new(vec![
        planner_answer(
            "click",
            "Name field",
            100,
            100,
            "",
            json!([queued("click", "Send button", 200, 200, "")]),
            "",
        ),
        planner_answer("type", "Note field", 300, 300, "hello", json!([]), ""),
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
    let screen = marked_screen(&[NormPoint::new(0.1, 0.1), NormPoint::new(0.2, 0.2)]);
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
    let Step::Act { target, .. } = &step else {
        panic!("expected an action, got {step:?}");
    };
    // The send never ran: the queue dropped and the planner chose again.
    assert_eq!(target, "Note field");
    assert_eq!(
        recorder.escalations(),
        vec!["ahead_dropped (risky_step)".to_owned()]
    );
}
