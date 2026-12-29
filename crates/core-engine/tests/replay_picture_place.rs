// Test fixtures use unwrap to keep assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::{Action, Answer, DecisionResponse, MouseButton, NormBox, NormPoint, TraceEvent};
use common::{FakeChatModel, FakeRecorder, frame_from_image};
use core_engine::{
    DirectPolicy, Ledger, Policy, ReplayPolicy, Step,
    replay::{RecipeAction, RecipeStep, picture},
};
use image::{Rgb, RgbImage};
use replay_support::{ScriptedDecider, context, direct_answer, last_from_step, pass, recipe};

const W: u32 = 320;
const H: u32 = 240;

fn click() -> NormPoint {
    NormPoint::new(0.75, 0.5)
}

fn hit() -> NormPoint {
    NormPoint::new(80.0 / 320.0, 64.0 / 240.0)
}

fn screen(x: u32, y: u32) -> RgbImage {
    let mut image = RgbImage::from_pixel(W, H, Rgb([240, 240, 240]));
    for py in y..y + 32 {
        for px in x..x + 80 {
            image.put_pixel(px, py, Rgb([30, 60, 160]));
        }
    }
    image
}

fn saved_picture() -> picture::StepPicture {
    picture::cut(&screen(200, 96), click()).unwrap()
}

fn click_action(at: NormPoint) -> Action {
    Action::Click {
        at,
        button: MouseButton::Left,
        count: 1,
    }
}

fn step_action(step: &Step) -> Action {
    let Step::Act { action, .. } = step else {
        panic!("expected an action, got {step:?}");
    };
    action.clone()
}

fn saved_step(patch: picture::StepPicture) -> RecipeStep {
    RecipeStep::new(RecipeAction::new("click"), "Button", false).with_picture(Some(patch))
}

fn policy_with(
    saved: RecipeStep,
    planner: Arc<FakeChatModel>,
    decider: Arc<ScriptedDecider>,
) -> ReplayPolicy {
    ReplayPolicy::new(
        decider,
        Some(recipe("same goal", vec![saved])),
        Box::new(DirectPolicy::new(planner)),
    )
}

async fn first_step(
    policy: &mut ReplayPolicy,
    frame: &agent_types::Frame,
    recorder: &FakeRecorder,
) -> Step {
    policy
        .next_step(
            context("same goal", &Ledger::new(), frame, 0, None),
            recorder,
        )
        .await
        .unwrap()
}

fn located_response(box_: NormBox, visible: f64) -> DecisionResponse {
    let mut response = pass();
    response.answers.insert(
        "visible".into(),
        Answer::YesNo {
            probability: visible,
        },
    );
    response.answers.insert(
        "where".into(),
        Answer::Locate {
            point: box_.center(),
            bbox: Some(box_),
            confidence: 1.0,
        },
    );
    response
}

fn has_escalation(recorder: &FakeRecorder, reason: &str) -> bool {
    recorder.events().iter().any(
        |event| matches!(event, TraceEvent::Escalation { reason: value, .. } if value == reason),
    )
}

#[tokio::test]
async fn same_place_needs_no_decider() {
    let planner = Arc::new(FakeChatModel::from_json(Vec::new()));
    let decider = ScriptedDecider::new(Vec::new());
    let mut policy = policy_with(
        saved_step(saved_picture()),
        planner.clone(),
        decider.clone(),
    );
    let recorder = FakeRecorder::default();
    let step = first_step(&mut policy, &frame_from_image(screen(200, 96)), &recorder).await;
    assert_eq!(step_action(&step), click_action(click()));
    assert!(decider.requests().is_empty());
    assert!(planner.requests().is_empty());
    assert!(has_escalation(&recorder, "found_by_picture"));
}

#[tokio::test]
async fn elsewhere_with_a_box_holding_the_hit_clicks_the_hit() {
    let planner = Arc::new(FakeChatModel::from_json(Vec::new()));
    let decider = ScriptedDecider::new(vec![located_response(
        NormBox::new(0.20, 0.20, 0.30, 0.35),
        1.0,
    )]);
    let mut policy = policy_with(saved_step(saved_picture()), planner, decider.clone());
    let recorder = FakeRecorder::default();
    let step = first_step(&mut policy, &frame_from_image(screen(40, 40)), &recorder).await;
    assert_eq!(step_action(&step), click_action(hit()));
    assert_eq!(decider.requests().len(), 1);
    assert!(has_escalation(&recorder, "picture_elsewhere"));
}

#[tokio::test]
async fn elsewhere_in_another_row_gets_a_second_look_then_the_planner() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let doubt = located_response(NormBox::new(0.20, 0.70, 0.30, 0.85), 1.0);
    let decider = ScriptedDecider::new(vec![doubt.clone(), doubt]);
    let mut policy = policy_with(
        saved_step(saved_picture()),
        planner.clone(),
        decider.clone(),
    );
    let frame = frame_from_image(screen(40, 40));
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let first = first_step(&mut policy, &frame, &recorder).await;
    assert!(matches!(
        first,
        Step::Act {
            action: Action::Wait { .. },
            ..
        }
    ));
    let wait = last_from_step(&first, 0.0);
    let second = policy
        .next_step(
            context("same goal", &ledger, &frame, 1, Some(&wait)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(second, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
    assert!(has_escalation(
        &recorder,
        "second_look (picture_and_model_disagree)"
    ));
    assert!(has_escalation(
        &recorder,
        "pause: picture_and_model_disagree"
    ));
}

#[tokio::test]
async fn elsewhere_with_no_visible_target_never_clicks() {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let doubt = located_response(NormBox::new(0.20, 0.70, 0.30, 0.85), 0.0);
    let decider = ScriptedDecider::new(vec![doubt.clone(), doubt]);
    let mut policy = policy_with(
        saved_step(saved_picture()),
        planner.clone(),
        decider.clone(),
    );
    let frame = frame_from_image(screen(40, 40));
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let first = first_step(&mut policy, &frame, &recorder).await;
    assert!(matches!(
        first,
        Step::Act {
            action: Action::Wait { .. },
            ..
        }
    ));
    let wait = last_from_step(&first, 0.0);
    let second = policy
        .next_step(
            context("same goal", &ledger, &frame, 1, Some(&wait)),
            &recorder,
        )
        .await
        .unwrap();
    assert!(matches!(second, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
    assert!(has_escalation(
        &recorder,
        "second_look (target_not_visible)"
    ));
}

#[test]
fn old_picture_json_and_place_round_trip() {
    let saved = saved_step(saved_picture());
    let mut old = serde_json::to_value(&saved).unwrap();
    old["picture"].as_object_mut().unwrap().remove("place");
    let old: RecipeStep = serde_json::from_value(old).unwrap();
    assert_eq!(old.picture.as_ref().unwrap().place, None);
    let json = serde_json::to_string(&saved).unwrap();
    let back: RecipeStep = serde_json::from_str(&json).unwrap();
    assert_eq!(back, saved);
    assert_eq!(back.picture.as_ref().unwrap().place, Some((240, 120)));
}

#[tokio::test]
async fn old_picture_without_a_place_keeps_the_old_fast_path() {
    let saved = saved_step(saved_picture());
    let mut old = serde_json::to_value(&saved).unwrap();
    old["picture"].as_object_mut().unwrap().remove("place");
    let old: RecipeStep = serde_json::from_value(old).unwrap();
    let planner = Arc::new(FakeChatModel::from_json(Vec::new()));
    let decider = ScriptedDecider::new(Vec::new());
    let mut policy = policy_with(old, planner, decider.clone());
    let recorder = FakeRecorder::default();
    let step = first_step(&mut policy, &frame_from_image(screen(40, 40)), &recorder).await;
    assert_eq!(step_action(&step), click_action(hit()));
    assert!(decider.requests().is_empty());
}
