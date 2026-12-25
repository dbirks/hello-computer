//! The repeat check of `DirectPolicy`, driven with fakes only: a fake chat
//! model scripts the planner answers and a fake recorder collects the trace.
#![allow(clippy::unwrap_used)] // test assertions; the fakes keep them readable

mod common;

use std::sync::Arc;

use agent_types::{
    Action, ChatPart, Effort, Frame, MouseButton, NormPoint, TraceEvent, WindowInfo,
};
use common::*;
use core_engine::direct::SYSTEM_PROMPT;
use core_engine::{DirectPolicy, LastAction, Ledger, Policy, Step, StepContext};
use image::{Rgb, RgbImage};
use serde_json::{Value, json};

fn answer(action: &str, target: &str, x: i64, y: i64) -> Value {
    json!({
        "seen": "The screen is unchanged.",
        "progress": "",
        "action": action,
        "target": target,
        "x": x,
        "y": y,
        "text": "",
        "amount": json!(0),
        "risky": false
    })
}

fn context<'a>(
    ledger: &'a Ledger,
    frame: &'a Frame,
    last: Option<&'a LastAction>,
    tick: u32,
) -> StepContext<'a> {
    StepContext {
        goal: "Add the Tin Travel Candle to my basket",
        ledger,
        frame,
        window: None,
        tick,
        last,
        effort: Effort::Low,
        turn_limit: Some(12),
    }
}

fn click_action(x: i64, y: i64) -> Action {
    Action::Click {
        at: NormPoint::from_thousandths(x as f64, y as f64),
        button: MouseButton::Left,
        count: 1,
    }
}

fn escalations(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

fn act_target(step: &Step) -> String {
    match step {
        Step::Act { target, .. } => target.clone(),
        other => panic!("not an act: {other:?}"),
    }
}

/// A frame with a white bar of `8 * (step + 1)` pixels on black, so four of
/// these read like a counter that grows: every consecutive pair of screens
/// is clearly different. 128 x 96 is big enough for the window comparison to
/// have windows to slide over.
fn counter_frame(step: usize) -> Frame {
    let mut image = RgbImage::new(128, 96);
    let width = 8 * u32::try_from(step + 1).unwrap_or(128);
    for y in 0..96 {
        for x in 0..width.min(128) {
            image.put_pixel(x, y, Rgb([255, 255, 255]));
        }
    }
    frame_from_image(image)
}

/// A uniform grey screen, 64 x 48: big enough for the window comparison to
/// have windows to slide over.
fn screen(gray: u8) -> Frame {
    frame_from_image(RgbImage::from_pixel(64, 48, Rgb([gray, gray, gray])))
}

#[tokio::test]
async fn the_third_identical_action_is_refused_and_the_second_answer_is_used() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Search products field", 250, 354),
    ]));
    let mut policy = DirectPolicy::new(model.clone()).with_refuse_repeats(true);
    let recorder = FakeRecorder::default();
    let frame = screen(100);
    let window = WindowInfo {
        title: "Window".into(),
        class: "test".into(),
    };
    let action = click_action(500, 563);
    let last = LastAction::new(action.clone(), "Clear filters button", 0.0);

    // Turn 1 and turn 2: the first proposal and the first repeat both run.
    let mut ledger = Ledger::new();
    let mut ctx = context(&ledger, &frame, None, 0);
    ctx.window = Some(&window);
    let first = policy.next_step(ctx, &recorder).await.unwrap();
    assert_eq!(act_target(&first), "Clear filters button");
    ledger.push("Did: click \"Clear filters button\". Screen unchanged.");
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 1), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&second), "Clear filters button");

    // Turn 3: the third proposal from the same screen is refused, and the
    // second answer of the same turn is the decision.
    ledger.push("Did: click \"Clear filters button\". Screen unchanged.");
    let third = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&third), "Search products field");

    assert_eq!(escalations(&recorder), vec!["refused_repeat".to_owned()]);
    let requests = model.requests();
    assert_eq!(requests.len(), 4);
    // The refused request carries one extra paragraph, at the end of the
    // text and before the screenshot; the zones before it are unchanged.
    let parts = &requests[3].turns[1].parts;
    assert_eq!(parts.len(), 4);
    assert!(
        matches!(&parts[0], ChatPart::Text(text) if text.starts_with("Goal: Add the Tin Travel Candle"))
    );
    assert!(matches!(&parts[1], ChatPart::Text(text) if text.contains("Window: unknown")));
    assert!(matches!(
        &parts[2],
        ChatPart::Text(text)
            if text.contains("STOP:")
                && text.contains("Clear filters button")
                && text.contains("ask_user")
    ));
    assert!(matches!(parts[3], ChatPart::Image(_)));
    let prompts: Vec<_> = recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::PlannerRequest { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .collect();
    assert!(prompts[3].contains("STOP:"));
    assert!(!prompts[0].contains("STOP:"));
}

#[tokio::test]
async fn a_skipped_click_is_not_counted_as_done() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Search products field", 250, 354),
    ]));
    let mut policy = DirectPolicy::new(model.clone()).with_refuse_repeats(true);
    let recorder = FakeRecorder::default();
    let frame = screen(100);
    let action = click_action(500, 563);
    let last = LastAction::new(action.clone(), "Clear filters button", 0.0);

    // Turn 1: the first proposal; it runs, and the next decision counts it.
    let mut ledger = Ledger::new();
    let first = policy
        .next_step(context(&ledger, &frame, None, 0), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&first), "Clear filters button");
    ledger.push("Did: click \"Clear filters button\". Screen unchanged.");
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 1), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&second), "Clear filters button");
    // The engine skips the second proposal before it runs.
    policy.action_not_run();
    // Turn 3: the engine's last action is still the older one that ran.
    // The skipped proposal must not be confirmed by it: the memory still
    // holds one copy, so the third identical proposal is not a refused
    // repeat and the planner's own answer stands.
    ledger.push("Did: click \"Clear filters button\". Screen unchanged.");
    let third = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&third), "Clear filters button");
    assert!(escalations(&recorder).is_empty());
    assert_eq!(model.requests().len(), 3);
}

#[tokio::test]
async fn a_refused_click_is_not_counted_as_done() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Search products field", 250, 354),
    ]));
    let mut policy = DirectPolicy::new(model.clone()).with_refuse_repeats(true);
    let recorder = FakeRecorder::default();
    let frame = screen(100);
    let action = click_action(500, 563);
    let last = LastAction::new(action.clone(), "Clear filters button", 0.0);

    // The same run as above, but the engine refuses the second proposal
    // instead of skipping it: a refused click never ran either, and its
    // proposal must be dropped the same way.
    let mut ledger = Ledger::new();
    let first = policy
        .next_step(context(&ledger, &frame, None, 0), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&first), "Clear filters button");
    ledger.push("Did: click \"Clear filters button\". Screen unchanged.");
    let second = policy
        .next_step(context(&ledger, &frame, Some(&last), 1), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&second), "Clear filters button");
    policy.action_refused();
    ledger.push("Did: click \"Clear filters button\". Screen unchanged.");
    let third = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&third), "Clear filters button");
    assert!(escalations(&recorder).is_empty());
    assert_eq!(model.requests().len(), 3);
}

#[tokio::test]
async fn a_repeat_on_a_different_looking_screen_is_allowed() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
    ]));
    let mut policy = DirectPolicy::new(model.clone()).with_refuse_repeats(true);
    let recorder = FakeRecorder::default();
    let before = screen(0);
    let after = screen(255);
    let action = click_action(500, 563);
    let last = LastAction::new(action.clone(), "Clear filters button", 0.0);

    let mut ledger = Ledger::new();
    let first = policy
        .next_step(context(&ledger, &before, None, 0), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&first), "Clear filters button");
    ledger.push("Did: click \"Clear filters button\". Screen changed.");
    // The screen looks different now, so the same action is not a repeat.
    let second = policy
        .next_step(context(&ledger, &after, Some(&last), 1), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&second), "Clear filters button");
    assert_eq!(escalations(&recorder), Vec::<String>::new());
    assert_eq!(model.requests().len(), 2);
}

#[tokio::test]
async fn a_plus_button_pressed_four_times_is_never_refused() {
    // Four screens of a counter that grows: every consecutive pair is
    // clearly different, so no earlier copy of the press matches.
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "Add one button", 800, 400),
        answer("click", "Add one button", 800, 400),
        answer("click", "Add one button", 800, 400),
        answer("click", "Add one button", 800, 400),
    ]));
    let mut policy = DirectPolicy::new(model.clone()).with_refuse_repeats(true);
    let recorder = FakeRecorder::default();
    let frames: Vec<Frame> = (0..4).map(counter_frame).collect();
    let action = click_action(800, 400);
    let last = LastAction::new(action.clone(), "Add one button", 0.5);

    let mut ledger = Ledger::new();
    for tick in 0..4u32 {
        let previous = if tick == 0 { None } else { Some(&last) };
        let step = policy
            .next_step(
                context(&ledger, &frames[tick as usize], previous, tick),
                &recorder,
            )
            .await
            .unwrap();
        assert_eq!(act_target(&step), "Add one button", "tick {tick}");
        ledger.push("Did: click \"Add one button\". Screen changed.");
    }
    assert_eq!(escalations(&recorder), Vec::<String>::new());
    assert_eq!(model.requests().len(), 4);
}

#[tokio::test]
async fn two_refused_answers_end_in_ask_user() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
    ]));
    let mut policy = DirectPolicy::new(model.clone()).with_refuse_repeats(true);
    let recorder = FakeRecorder::default();
    let frame = screen(100);
    let action = click_action(500, 563);
    let last = LastAction::new(action.clone(), "Clear filters button", 0.0);

    let mut ledger = Ledger::new();
    let _ = policy
        .next_step(context(&ledger, &frame, None, 0), &recorder)
        .await
        .unwrap();
    ledger.push("Did: click \"Clear filters button\". Screen unchanged.");
    let _ = policy
        .next_step(context(&ledger, &frame, Some(&last), 1), &recorder)
        .await
        .unwrap();
    // The third proposal is refused; the second answer is the same refused
    // action again, so the turn ends in AskUser.
    let step = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    match step {
        Step::AskUser { question } => {
            assert!(question.contains("kept trying"), "{question}");
            assert!(question.contains("Clear filters button"), "{question}");
        }
        other => panic!("expected AskUser, got {other:?}"),
    }
    assert_eq!(escalations(&recorder), vec!["refused_repeat".to_owned()]);
    assert_eq!(model.requests().len(), 4);
}

#[tokio::test]
async fn a_correction_clears_the_memory() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
        json!({"goal": "Look at the filters instead"}),
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
    ]));
    let mut policy = DirectPolicy::new(model.clone()).with_refuse_repeats(true);
    let recorder = FakeRecorder::default();
    let frame = screen(100);
    let action = click_action(500, 563);
    let last = LastAction::new(action.clone(), "Clear filters button", 0.0);

    let mut ledger = Ledger::new();
    let _ = policy
        .next_step(context(&ledger, &frame, None, 0), &recorder)
        .await
        .unwrap();
    ledger.push("Did: click \"Clear filters button\". Screen unchanged.");
    let _ = policy
        .next_step(context(&ledger, &frame, Some(&last), 1), &recorder)
        .await
        .unwrap();
    // The user corrects the run: the memory is cleared, so the proposals
    // after the correction start from scratch and are never refused.
    ledger.push("UserUpdate: actually look at the filters instead");
    let third = policy
        .next_step(context(&ledger, &frame, Some(&last), 2), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&third), "Clear filters button");
    let fourth = policy
        .next_step(context(&ledger, &frame, Some(&last), 3), &recorder)
        .await
        .unwrap();
    assert_eq!(act_target(&fourth), "Clear filters button");

    assert_eq!(escalations(&recorder), Vec::<String>::new());
    // Five calls: four planner calls and the one restatement of the goal.
    assert_eq!(model.requests().len(), 5);
    assert!(
        recorder
            .events()
            .iter()
            .any(|event| { matches!(event, TraceEvent::GoalRestated { .. }) })
    );
}

#[tokio::test]
async fn with_the_option_off_nothing_changes_and_requests_stay_the_same() {
    let model = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
        answer("click", "Clear filters button", 500, 563),
    ]));
    // The default constructor: the check is off.
    let mut policy = DirectPolicy::new(model.clone());
    let recorder = FakeRecorder::default();
    let frame = screen(100);
    let last = LastAction::new(click_action(500, 563), "Clear filters button", 0.0);

    let mut ledger = Ledger::new();
    for tick in 0..3u32 {
        let previous = if tick == 0 { None } else { Some(&last) };
        let step = policy
            .next_step(context(&ledger, &frame, previous, tick), &recorder)
            .await
            .unwrap();
        // Even the third identical proposal runs: nothing is refused.
        assert_eq!(act_target(&step), "Clear filters button");
        ledger.push("Did: click \"Clear filters button\". Screen unchanged.");
    }
    assert_eq!(escalations(&recorder), Vec::<String>::new());
    assert_eq!(model.requests().len(), 3);
    // Every request has the old shape: goal zone, volatile tail, image.
    for request in &model.requests() {
        assert_eq!(request.turns[1].parts.len(), 3);
    }
    // The first prompt is byte-identical to the prompt without the check.
    let golden = format!(
        "{SYSTEM_PROMPT}\n\n\
Goal: Add the Tin Travel Candle to my basket\n\nSo far:\nNothing yet.\n\n\
Turn 1 of 12.\nWindow: unknown\nLast action: none. Screen changed: not applicable."
    );
    let first_prompt = recorder
        .events()
        .iter()
        .find_map(|event| match event {
            TraceEvent::PlannerRequest { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(first_prompt, golden);
}
