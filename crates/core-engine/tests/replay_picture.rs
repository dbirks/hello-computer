// Test fixtures use unwrap to keep assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::{fs, path::PathBuf, sync::Arc, time::Instant};

use agent_types::{Action, Frame, MouseButton, NormPoint, TraceEvent};
use common::{FakeChatModel, FakeRecorder, frame_from_image};
use core_engine::{
    DirectPolicy, Ledger, Policy, ReplayPolicy, Step,
    replay::{Recipe, RecipeAction, RecipeStep, picture, picture::Found},
};
use image::{Rgb, RgbImage};
use replay_support::{ScriptedDecider, context, direct_answer, pass, recipe};

const W: u32 = 320;
const H: u32 = 240;
const DARK: Rgb<u8> = Rgb([30, 60, 160]);
const RED: Rgb<u8> = Rgb([200, 40, 40]);

/// The click of the tests: pixel (240, 120), inside the button of
/// [`button_screen`]; both fractions are exact in binary.
fn click() -> NormPoint {
    NormPoint::new(0.75, 0.5)
}

fn flat(w: u32, h: u32, color: Rgb<u8>) -> RgbImage {
    let mut image = RgbImage::new(w, h);
    for pixel in image.pixels_mut() {
        *pixel = color;
    }
    image
}

/// One dark button on a light background: far from blank, far from flat.
fn button_screen() -> RgbImage {
    let mut image = flat(W, H, Rgb([240, 240, 240]));
    button(&mut image, 200, 96, 80, 32, DARK);
    image
}

fn button(image: &mut RgbImage, x: u32, y: u32, width: u32, height: u32, color: Rgb<u8>) {
    for py in y..y + height {
        for px in x..x + width {
            image.put_pixel(px, py, color);
        }
    }
}

fn has_escalation(recorder: &FakeRecorder, reason: &str) -> bool {
    recorder.events().iter().any(
        |event| matches!(event, TraceEvent::Escalation { reason: value, .. } if value == reason),
    )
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

/// A replay policy on the goal of the tests, with one saved step.
fn policy_with(
    saved: RecipeStep,
    planner: Arc<FakeChatModel>,
    decider: Arc<ScriptedDecider>,
) -> ReplayPolicy {
    ReplayPolicy::new(
        planner.clone(),
        decider,
        Some(recipe("same goal", vec![saved])),
        Box::new(DirectPolicy::new(planner)),
    )
}

/// The first turn of the recipe on a frame, under the goal of the tests.
async fn first_step(policy: &mut ReplayPolicy, frame: &Frame, recorder: &FakeRecorder) -> Step {
    let ledger = Ledger::new();
    policy
        .next_step(context("same goal", &ledger, frame, 0, None), recorder)
        .await
        .unwrap()
}

fn click_step(target: &str, risky: bool, patch: picture::StepPicture) -> RecipeStep {
    RecipeStep::new(RecipeAction::new("click"), target, risky).with_picture(Some(patch))
}

#[test]
fn the_search_finds_one_place_several_or_nowhere() {
    let screen = button_screen();
    let patch = picture::cut(&screen, click()).unwrap();
    // The button where it was saved: one place, at the click.
    assert_eq!(picture::find(&patch, &screen), Found::One(click()));
    // The same button again, far away: a patch window lands on it the
    // same way, so two places.
    let mut several = button_screen();
    button(&mut several, 40, 170, 80, 32, DARK);
    assert_eq!(picture::find(&patch, &several), Found::Several);
    // The button changed: nowhere. A screen of another size: nowhere.
    let mut changed = button_screen();
    button(&mut changed, 200, 96, 80, 32, RED);
    assert_eq!(picture::find(&patch, &changed), Found::Nowhere);
    let other = flat(W * 2, H * 2, Rgb([240, 240, 240]));
    assert_eq!(picture::find(&patch, &other), Found::Nowhere);
}

#[test]
fn a_click_near_the_edge_keeps_the_right_spot() {
    let mut screen = flat(W, H, Rgb([240, 240, 240]));
    button(&mut screen, 0, 0, 60, 20, Rgb([20, 20, 20]));
    // The click sits at pixel (40, 0): the centred patch would start
    // outside the screen, so it moves inside and the click keeps its place.
    let click = NormPoint::new(40.0 / 320.0, 0.0);
    let patch = picture::cut(&screen, click).unwrap();
    assert_eq!((patch.click_x, patch.click_y), (40, 0));
    assert_eq!(
        picture::find(&patch, &screen),
        Found::One(NormPoint::new(0.125, 0.0))
    );
}

#[test]
fn a_blank_patch_is_not_saved() {
    let flat_screen = flat(W, H, Rgb([0, 0, 0]));
    assert!(picture::cut(&flat_screen, click()).is_none());
}

#[test]
fn a_recipe_file_without_pictures_still_loads_and_a_picture_survives_json() {
    let text =
        r#"{"goal":"g","steps":[{"action":{"kind":"click"},"target":"Button","risky":false}]}"#;
    let recipe: Recipe = serde_json::from_str(text).unwrap();
    assert!(recipe.steps[0].picture.is_none());
    // A step without a picture writes no picture key.
    let value = serde_json::to_value(&recipe.steps[0]).unwrap();
    assert!(value.get("picture").is_none());
    // A step with a picture makes the round trip whole.
    let step = RecipeStep::new(RecipeAction::new("click"), "Button", false)
        .with_picture(picture::cut(&button_screen(), click()));
    let json = serde_json::to_string(&step).unwrap();
    let back: RecipeStep = serde_json::from_str(&json).unwrap();
    assert_eq!(back, step);
}

#[tokio::test]
async fn one_makes_no_decider_call() {
    let saved = click_step(
        "Button",
        false,
        picture::cut(&button_screen(), click()).unwrap(),
    );
    let planner = Arc::new(FakeChatModel::from_json(Vec::new()));
    let decider = ScriptedDecider::new(Vec::new());
    let mut policy = policy_with(saved, planner.clone(), decider.clone());
    let frame = frame_from_image(button_screen());
    let recorder = FakeRecorder::default();
    let step = first_step(&mut policy, &frame, &recorder).await;
    assert_eq!(step_action(&step), click_action(click()));
    assert!(decider.requests().is_empty());
    assert!(planner.requests().is_empty());
    assert!(has_escalation(&recorder, "found_by_picture"));
}

#[tokio::test]
async fn a_risky_step_with_a_picture_still_goes_to_the_planner() {
    let saved = click_step(
        "Send button",
        true,
        picture::cut(&button_screen(), click()).unwrap(),
    );
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(Vec::new());
    let mut policy = policy_with(saved, planner.clone(), decider.clone());
    let frame = frame_from_image(button_screen());
    let recorder = FakeRecorder::default();
    let step = first_step(&mut policy, &frame, &recorder).await;
    assert!(matches!(step, Step::Done { .. }));
    assert!(decider.requests().is_empty());
    assert_eq!(planner.requests().len(), 1);
    assert!(has_escalation(&recorder, "pause: risky_step"));
    assert!(!has_escalation(&recorder, "found_by_picture"));
}

/// A picture the search cannot act on: the turn goes on as before, the
/// decider is asked and its located point runs the step.
async fn a_missed_picture_goes_on_with_the_decider(frame: RgbImage, reason: &str) {
    let saved = click_step(
        "Button",
        false,
        picture::cut(&button_screen(), click()).unwrap(),
    );
    let planner = Arc::new(FakeChatModel::from_json(Vec::new()));
    let decider: Arc<ScriptedDecider> = ScriptedDecider::new(vec![pass()]);
    let mut policy = policy_with(saved, planner.clone(), decider.clone());
    let frame = frame_from_image(frame);
    let recorder = FakeRecorder::default();
    let step = first_step(&mut policy, &frame, &recorder).await;
    assert_eq!(decider.requests().len(), 1);
    assert!(has_escalation(&recorder, reason));
    // The scripted decider located the target at 0.25, 0.75.
    assert_eq!(step_action(&step), click_action(NormPoint::new(0.25, 0.75)));
}

#[tokio::test]
async fn several_and_nowhere_go_on_with_the_decider() {
    let mut several = button_screen();
    button(&mut several, 40, 170, 80, 32, DARK);
    a_missed_picture_goes_on_with_the_decider(several, "picture_several").await;
    let mut nowhere = button_screen();
    button(&mut nowhere, 200, 96, 80, 32, RED);
    a_missed_picture_goes_on_with_the_decider(nowhere, "picture_nowhere").await;
}

#[test]
fn a_trace_gains_the_picture_of_its_clicks_and_without_frames_still_loads() {
    let dir = tempfile::tempdir().unwrap();
    let frames = dir.path().join("frames");
    fs::create_dir(&frames).unwrap();
    let raw = frames.join("tick_000_raw.png");
    button_screen().save(&raw).unwrap();
    let events = trace_events();
    let path = write_trace(dir.path(), &events);
    let recipe = Recipe::from_trace(&path).unwrap();
    let picture = recipe.steps[0].picture.as_ref().unwrap();
    assert_eq!((picture.width, picture.height), (96, 28));
    assert_eq!((picture.screen_width, picture.screen_height), (W, H));
    assert_eq!((picture.click_x, picture.click_y), (48, 14));
    assert_eq!(
        picture::find(picture, &button_screen()),
        Found::One(click())
    );
    // The same trace without frames: the recipe still builds, no picture.
    let bare = tempfile::tempdir().unwrap();
    let path = write_trace(bare.path(), &events);
    let recipe = Recipe::from_trace(&path).unwrap();
    assert!(recipe.steps[0].picture.is_none());
}

#[test]
fn a_full_screen_search_is_quick() {
    let mut screen = flat(1280, 800, Rgb([240, 240, 240]));
    // A button shorter than the patch: the background rows pin the place.
    button(&mut screen, 600, 390, 80, 20, DARK);
    let click = NormPoint::new(0.5, 0.5); // pixel (640, 400), in the button
    let patch = picture::cut(&screen, click).unwrap();
    let started = Instant::now();
    let found = picture::find(&patch, &screen);
    let elapsed = started.elapsed();
    assert_eq!(found, Found::One(click));
    // A release build has to stay under 30 ms; this is a debug build, so
    // the bound is loose and the measured time is printed for the report.
    assert!(elapsed.as_millis() < 10_000);
    eprintln!("one 1280x800 picture search took {elapsed:?} in a debug build");
}

fn trace_events() -> Vec<TraceEvent> {
    vec![
        TraceEvent::RunStarted {
            goal: "old goal".into(),
            policy: "direct".into(),
        },
        TraceEvent::ActionExec {
            tick: 0,
            action: click_action(click()),
            target: "Button".into(),
            took_ms: 1,
        },
        TraceEvent::ScreenDiff {
            tick: 0,
            changed: 0.2,
        },
        TraceEvent::OracleResult {
            passed: true,
            detail: "passed".into(),
        },
    ]
}

fn write_trace(dir: &std::path::Path, events: &[TraceEvent]) -> PathBuf {
    let path = dir.join("trace.jsonl");
    let lines: Vec<String> = events
        .iter()
        .map(|e| serde_json::to_string(e).unwrap())
        .collect();
    fs::write(&path, lines.join("\n")).unwrap();
    path
}

#[test]
fn a_small_change_inside_the_patch_is_not_the_saved_button() {
    // A like heart that is filled now, or another digit: about a hundred
    // pixels of the patch differ, everything around them is the same.
    let before = button_screen();
    let saved = picture::cut(&before, click()).unwrap();
    let mut after = before.clone();
    let (x, y) = (240, 120);
    button(&mut after, x - 5, y - 5, 10, 10, Rgb([200, 40, 60]));
    assert!(matches!(picture::find(&saved, &before), Found::One(_)));
    assert_eq!(picture::find(&saved, &after), Found::Nowhere);
}

#[test]
fn an_empty_field_is_saved_with_its_label() {
    // Close to the click there is only white; the larger patch reaches the
    // dark label above the field.
    let mut screen = flat(W, H, Rgb([255, 255, 255]));
    button(&mut screen, 140, 85, 60, 10, DARK);
    let saved = picture::cut(&screen, NormPoint::new(0.5, 0.5)).unwrap();
    assert_eq!((saved.width, saved.height), picture::PATCH_SIZES[1]);
    assert_eq!(
        picture::find(&saved, &screen),
        Found::One(NormPoint::new(0.5, 0.5))
    );
}
