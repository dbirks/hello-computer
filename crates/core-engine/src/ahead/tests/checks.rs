//! The code checks of one queued step, built from plain pieces: one check
//! broken at a time against a turn where everything else passes.

// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

use agent_types::{Action, NormPoint};
use image::{Rgb, RgbImage};

use super::marked_screen;
use crate::{
    ahead::queue::{Check, CheckInput, QueuedStep, check},
    ledger::Ledger,
    policy::{LastAction, Step},
};

fn click_action() -> Action {
    Action::Click {
        at: NormPoint::new(0.2, 0.2),
        button: agent_types::MouseButton::Left,
        count: 1,
    }
}

fn queued_step() -> QueuedStep {
    QueuedStep {
        step: Step::Act {
            action: click_action(),
            target: "Details button".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        },
        point: NormPoint::new(0.2, 0.2),
    }
}

fn input<'a>(
    returned: Option<(&'a Action, &'a str)>,
    last: Option<&'a LastAction>,
    planned: Option<&'a RgbImage>,
    now: &'a RgbImage,
    queued: &'a QueuedStep,
    ledger: &'a Ledger,
    ledger_len: usize,
) -> CheckInput<'a> {
    CheckInput {
        returned,
        last,
        planned,
        now,
        queued,
        ledger,
        ledger_len,
    }
}

/// A turn where everything passes, so one check can be broken at a time.
fn passing() -> (Action, String, LastAction, RgbImage, QueuedStep, Ledger) {
    let action = click_action();
    let target = "Name field".to_owned();
    let last = LastAction::new(action.clone(), target.clone(), 0.5);
    let now = marked_screen(&[NormPoint::new(0.2, 0.2)]);
    let queued = queued_step();
    let ledger = Ledger::new();
    (action, target, last, now, queued, ledger)
}

#[test]
fn a_matching_run_passes() {
    let (action, target, last, now, queued, ledger) = passing();
    let planned = marked_screen(&[NormPoint::new(0.2, 0.2)]);
    let result = check(&input(
        Some((&action, target.as_str())),
        Some(&last),
        Some(&planned),
        &now,
        &queued,
        &ledger,
        0,
    ));
    assert!(matches!(result, Check::Run), "{result:?}");
}

#[test]
fn the_last_action_must_be_the_returned_one_and_must_have_run() {
    let (action, target, _last, now, queued, ledger) = passing();
    let planned = marked_screen(&[NormPoint::new(0.2, 0.2)]);
    // No record of the last action.
    let result = check(&input(
        Some((&action, target.as_str())),
        None,
        Some(&planned),
        &now,
        &queued,
        &ledger,
        0,
    ));
    assert!(matches!(result, Check::Drop("last_action_not_run")));
    // A different action ran.
    let other = LastAction::new(
        Action::Hover {
            at: NormPoint::new(0.5, 0.5),
        },
        "elsewhere",
        0.5,
    );
    let result = check(&input(
        Some((&action, target.as_str())),
        Some(&other),
        Some(&planned),
        &now,
        &queued,
        &ledger,
        0,
    ));
    assert!(matches!(result, Check::Drop("last_action_not_run")));
}

#[test]
fn an_unchanged_screen_drops_but_a_hover_passes() {
    let (action, target, mut last, now, queued, ledger) = passing();
    let planned = marked_screen(&[NormPoint::new(0.2, 0.2)]);
    last.changed = 0.0;
    let result = check(&input(
        Some((&action, target.as_str())),
        Some(&last),
        Some(&planned),
        &now,
        &queued,
        &ledger,
        0,
    ));
    assert!(matches!(result, Check::Drop("action_changed_nothing")));
    // The same unchanged screen passes when the action was a hover.
    let hover = LastAction::new(
        Action::Hover {
            at: NormPoint::new(0.2, 0.2),
        },
        target.as_str(),
        0.0,
    );
    let hover_action = hover.action.clone();
    let result = check(&input(
        Some((&hover_action, target.as_str())),
        Some(&hover),
        Some(&planned),
        &now,
        &queued,
        &ledger,
        0,
    ));
    assert!(matches!(result, Check::Run), "{result:?}");
}

#[test]
fn refusal_skip_and_interrupt_lines_drop_the_queue() {
    for line in [
        "The user refused: click \"Send\". Do not do this again.",
        "Skipped click \"Send\" because the instructions or screen changed.",
        "Typing interrupted after 3 of 10 characters.",
        "Fill interrupted: clicked the field; typed 2 of 10 characters.",
    ] {
        let (action, target, last, now, queued, _) = passing();
        let planned = marked_screen(&[NormPoint::new(0.2, 0.2)]);
        let mut ledger = Ledger::new();
        ledger.push("Did: click \"Name field\". Screen changed.");
        ledger.push(line);
        let result = check(&input(
            Some((&action, target.as_str())),
            Some(&last),
            Some(&planned),
            &now,
            &queued,
            &ledger,
            1,
        ));
        assert!(
            matches!(result, Check::Drop("refused_or_skipped")),
            "{line} must drop: {result:?}"
        );
    }
    // A plain `Did:` line does not.
    let (action, target, last, now, queued, _) = passing();
    let planned = marked_screen(&[NormPoint::new(0.2, 0.2)]);
    let mut ledger = Ledger::new();
    ledger.push("Did: click \"Name field\". Screen changed.");
    let result = check(&input(
        Some((&action, target.as_str())),
        Some(&last),
        Some(&planned),
        &now,
        &queued,
        &ledger,
        1,
    ));
    assert!(matches!(result, Check::Run), "{result:?}");
    // A ledger shorter than the mark means it was compacted away.
    let result = check(&input(
        Some((&action, target.as_str())),
        Some(&last),
        Some(&planned),
        &now,
        &queued,
        &ledger,
        5,
    ));
    assert!(matches!(result, Check::Drop("ledger_compacted")));
}

#[test]
fn the_spot_must_match_the_planner_picture_and_not_be_blank() {
    let (action, target, last, now, queued, ledger) = passing();
    let planned = marked_screen(&[NormPoint::new(0.2, 0.2)]);
    // A popup over the spot.
    let mut changed = marked_screen(&[NormPoint::new(0.2, 0.2)]);
    for pixel in changed.pixels_mut() {
        *pixel = Rgb([255, 255, 255]);
    }
    let result = check(&input(
        Some((&action, target.as_str())),
        Some(&last),
        Some(&planned),
        &changed,
        &queued,
        &ledger,
        0,
    ));
    assert!(matches!(result, Check::Drop("spot_changed")), "{result:?}");
    // An empty, one-coloured spot.
    let blank = RgbImage::from_pixel(64, 64, Rgb([0, 0, 0]));
    let result = check(&input(
        Some((&action, target.as_str())),
        Some(&last),
        Some(&blank),
        &blank,
        &queued,
        &ledger,
        0,
    ));
    assert!(matches!(result, Check::Drop("spot_blank")), "{result:?}");
    // No planner picture to compare with.
    let result = check(&input(
        Some((&action, target.as_str())),
        Some(&last),
        None,
        &now,
        &queued,
        &ledger,
        0,
    ));
    assert!(matches!(result, Check::Drop("planner_picture_missing")));
}

#[test]
fn a_risky_queued_step_is_refused_by_the_words() {
    let queued = QueuedStep {
        step: Step::Act {
            action: Action::Click {
                at: NormPoint::new(0.2, 0.2),
                button: agent_types::MouseButton::Left,
                count: 1,
            },
            target: "Send button".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        },
        point: NormPoint::new(0.2, 0.2),
    };
    let (action, target, last, now, _, ledger) = passing();
    let planned = marked_screen(&[NormPoint::new(0.2, 0.2)]);
    let result = check(&input(
        Some((&action, target.as_str())),
        Some(&last),
        Some(&planned),
        &now,
        &queued,
        &ledger,
        0,
    ));
    assert!(matches!(result, Check::Drop("risky_step")), "{result:?}");
}
