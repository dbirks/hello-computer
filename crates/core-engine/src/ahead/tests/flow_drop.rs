//! The ways a queued step falls back to the planner: a correction between
//! two queued steps, a screen that did not change, and the one action
//! allowed to leave the screen as it was.

use agent_types::NormPoint;
use serde_json::json;

use super::{
    context,
    fakes::{FakePlanner, FakeRecorder},
    frame, last_for, ledger_with, marked_screen, marks, planner_answer, queued,
};
use crate::{
    AheadConfig, AheadPolicy, Ledger,
    policy::{Policy, Step},
};

#[tokio::test]
async fn a_correction_drops_the_queue_and_the_next_prompt_holds_it() {
    let planner = FakePlanner::new(vec![
        planner_answer(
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
        ),
        planner_answer("click", "Submit form", 500, 500, "", json!([]), ""),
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
    let fill = last_for(&step, 0.5);

    // The user corrects the run between the two queued steps.
    let corrected = ledger_with(&["UserUpdate: use the work address instead"]);
    let third = frame(screen);
    let step = policy
        .next_step(context(&corrected, &third, Some(&fill), 2), &recorder)
        .await
        .unwrap();
    let Step::Act { target, .. } = &step else {
        panic!("expected an action, got {step:?}");
    };
    assert_eq!(target, "Submit form");
    assert!(
        recorder
            .escalations()
            .contains(&"ahead_dropped (user_correction)".to_owned())
    );
    // The correction reached the prompt of the next planner call, and the
    // restated goal rides along, as in the direct policy.
    let prompt = planner.prompt(1);
    assert!(
        prompt.contains("UserUpdate: use the work address instead"),
        "{prompt}"
    );
    assert!(prompt.contains("Goal now: restated goal"), "{prompt}");
    // Three requests in all: the planner answer, the restatement, the
    // planner answer again.
    assert_eq!(planner.requests().len(), 3);
    assert_eq!(planner.planner_requests().len(), 2);
}

#[tokio::test]
async fn an_action_that_changed_nothing_drops_the_queue() {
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
    let screen = marked_screen(&marks());
    let first = frame(screen.clone());

    let step = policy
        .next_step(context(&ledger, &first, None, 0), &recorder)
        .await
        .unwrap();
    // The click ran but the screen stayed as it was.
    let click = last_for(&step, 0.0);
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
        vec!["ahead_dropped (action_changed_nothing)".to_owned()]
    );
}

#[tokio::test]
async fn a_hover_may_leave_the_screen_unchanged() {
    let planner = FakePlanner::new(vec![
        planner_answer(
            "hover",
            "Row",
            100,
            100,
            "",
            json!([queued("click", "Details button", 200, 200, "")]),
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
    let screen = marked_screen(&[NormPoint::new(0.1, 0.1), NormPoint::new(0.2, 0.2)]);
    let first = frame(screen.clone());

    let step = policy
        .next_step(context(&ledger, &first, None, 0), &recorder)
        .await
        .unwrap();
    // A hover is the one action allowed to leave the screen as it was.
    let hover = last_for(&step, 0.0);
    let second = frame(screen);
    let step = policy
        .next_step(context(&ledger, &second, Some(&hover), 1), &recorder)
        .await
        .unwrap();
    let Step::Act { target, .. } = &step else {
        panic!("expected an action, got {step:?}");
    };
    assert_eq!(target, "Details button");
    assert_eq!(recorder.escalations(), vec!["ahead_used".to_owned()]);
}
