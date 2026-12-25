// Handover tests: the recipe hands its last screen to the inner policy.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::{Action, ChatModel, ChatPart, ChatRequest, MouseButton, NormPoint};
use common::*;
use core_engine::{DirectPolicy, GrowingPolicy, LastAction, Ledger, Policy, ReplayPolicy};
use image::RgbImage;
use replay_support::*;

/// The two sentences a handover request carries, exact as in `growing.rs`.
const HANDOVER_BEFORE: &str = "The last steps came from a saved recipe of a run that finished such a task. Every target was checked on the screen before the step was carried out. The screen just before the last step:";
const HANDOVER_AFTER: &str = "The screen now, after that step, follows below. Do not repeat a step only because the page shows no confirmation.";

/// One line of the ledger per recipe step, the way the engine records them.
fn did(step: &str) -> String {
    format!("Did: click \"{step}\". Screen changed.")
}

fn click_action() -> Action {
    Action::Click {
        at: NormPoint::new(0.5, 0.5),
        button: MouseButton::Left,
        count: 1,
    }
}

/// The parts of the last user turn, the one the model reads most recently.
fn last_user_parts(request: &ChatRequest) -> &[ChatPart] {
    &request.turns.last().unwrap().parts
}

/// The gray level of a picture part; the fakes paint one color per frame.
fn image_color(part: &ChatPart) -> u8 {
    match part {
        ChatPart::Image(image) => image.get_pixel(0, 0).0[0],
        other => panic!("expected an image, got {other:?}"),
    }
}

fn image_count(request: &ChatRequest) -> usize {
    request
        .turns
        .iter()
        .map(|turn| {
            turn.parts
                .iter()
                .filter(|part| matches!(part, ChatPart::Image(_)))
                .count()
        })
        .sum()
}

/// Whether the last user turn carries one of the two handover sentences.
fn last_turn_has_handover_text(request: &ChatRequest) -> bool {
    last_user_parts(request).iter().any(|part| {
        matches!(
            part,
            ChatPart::Text(text) if text.as_str() == HANDOVER_BEFORE || text.as_str() == HANDOVER_AFTER
        )
    })
}

/// A replay policy with a growing inner policy, as `[engine]
/// replay_growing` builds it.
fn replay_with_growing(
    planner: Arc<FakeChatModel>,
    decider: Arc<ScriptedDecider>,
    recipe: Option<core_engine::replay::Recipe>,
    max_images: usize,
    handover: bool,
) -> ReplayPolicy {
    ReplayPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, decider, recipe)
        .with_planner_policy(Box::new(GrowingPolicy::new(
            Arc::clone(&planner) as Arc<dyn ChatModel>,
            max_images,
        )))
        .with_handover(handover)
}

#[tokio::test]
async fn off_the_inner_request_stays_a_plain_request() {
    // The option off changes nothing: the inner policy's first request is
    // the plain fresh one, one picture, no handover text.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Inner one",
    )]));
    let mut policy = replay_with_growing(
        Arc::clone(&planner),
        ScriptedDecider::new(vec![pass(), pass()]),
        Some(recipe(
            "same",
            vec![
                recipe_step("Step one", false),
                recipe_step("Step two", false),
            ],
        )),
        8,
        false,
    );
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frame_a = frame(10);
    policy
        .next_step(context("same", &ledger, &frame_a, 0, None), &recorder)
        .await
        .unwrap();
    ledger.push(did("Step one"));
    let frame_b = frame(20);
    let last_one = LastAction::new(click_action(), "Step one", 0.2);
    policy
        .next_step(
            context("same", &ledger, &frame_b, 1, Some(&last_one)),
            &recorder,
        )
        .await
        .unwrap();
    ledger.push(did("Step two"));
    let frame_c = frame(30);
    let last_two = LastAction::new(click_action(), "Step two", 0.2);
    let third = policy
        .next_step(
            context("same", &ledger, &frame_c, 2, Some(&last_two)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&third), "Inner one");
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(image_count(&requests[0]), 1);
    assert!(!last_turn_has_handover_text(&requests[0]));
    let parts = last_user_parts(&requests[0]);
    assert_eq!(parts.len(), 3);
}

#[tokio::test]
async fn on_the_first_inner_request_carries_the_handover_picture() {
    // A recipe of two steps, then the inner policy: its fresh request holds
    // the two pictures in the right order with the exact sentences, and the
    // first picture is the one step 2 was decided on. The request after
    // that has no new handover text.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Inner one"),
        direct_answer("click", "Inner two"),
    ]));
    let mut policy = replay_with_growing(
        Arc::clone(&planner),
        ScriptedDecider::new(vec![pass(), pass()]),
        Some(recipe(
            "same",
            vec![
                recipe_step("Step one", false),
                recipe_step("Step two", false),
            ],
        )),
        8,
        true,
    );
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();

    // Turn 0: step 1 runs on frame 10.
    let frame_a = frame(10);
    let first = policy
        .next_step(context("same", &ledger, &frame_a, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&first), "Step one");
    ledger.push(did("Step one"));

    // Turn 1: step 2 runs on frame 20 — this is the picture the handover
    // keeps, the screen step 2 was decided on.
    let frame_b = frame(20);
    let last_one = LastAction::new(click_action(), "Step one", 0.2);
    let second = policy
        .next_step(
            context("same", &ledger, &frame_b, 1, Some(&last_one)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&second), "Step two");
    ledger.push(did("Step two"));

    // Turn 2: the recipe is exhausted; the growing policy takes over with
    // the handover.
    let frame_c = frame(30);
    let last_two = LastAction::new(click_action(), "Step two", 0.2);
    let third = policy
        .next_step(
            context("same", &ledger, &frame_c, 2, Some(&last_two)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&third), "Inner one");
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    let parts = last_user_parts(&requests[0]);
    // Goal zone, the first sentence, the handover picture, the second
    // sentence, the volatile tail, the picture of this turn — in this order.
    assert_eq!(parts.len(), 6);
    assert!(matches!(&parts[0], ChatPart::Text(_)));
    assert!(matches!(&parts[1], ChatPart::Text(text) if text.as_str() == HANDOVER_BEFORE));
    assert_eq!(image_color(&parts[2]), 20);
    assert!(matches!(&parts[3], ChatPart::Text(text) if text.as_str() == HANDOVER_AFTER));
    assert!(matches!(&parts[4], ChatPart::Text(text) if text.starts_with("Window:")));
    assert_eq!(image_color(&parts[5]), 30);
    assert_eq!(image_count(&requests[0]), 2);
    ledger.push(did("Inner one"));

    // Turn 3: the continuation carries no new handover text.
    let frame_d = frame(40);
    let last_inner = LastAction::new(click_action(), "Inner one", 0.2);
    let fourth = policy
        .next_step(
            context("same", &ledger, &frame_d, 3, Some(&last_inner)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&fourth), "Inner two");
    let requests = planner.requests();
    assert_eq!(requests.len(), 2);
    assert!(!last_turn_has_handover_text(&requests[1]));
    let parts = last_user_parts(&requests[1]);
    // Delta, tail, picture: the handover is gone from the new request.
    assert_eq!(parts.len(), 3);
    assert!(matches!(&parts[0], ChatPart::Text(text) if text.starts_with("New since last turn:")));
    assert_eq!(image_color(&parts[2]), 40);
}

#[tokio::test]
async fn on_a_handover_in_the_middle_of_a_recipe() {
    // Valen is unsure about step 2: the inner policy takes the turn right
    // after step 1 ran, with the screen step 1 was decided on.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Inner mid",
    )]));
    let mut policy = replay_with_growing(
        Arc::clone(&planner),
        ScriptedDecider::new(vec![pass(), covered()]),
        Some(recipe(
            "same",
            vec![
                recipe_step("Step one", false),
                recipe_step("Step two", false),
                recipe_step("Step three", false),
            ],
        )),
        8,
        true,
    );
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frame_a = frame(10);
    policy
        .next_step(context("same", &ledger, &frame_a, 0, None), &recorder)
        .await
        .unwrap();
    ledger.push(did("Step one"));
    let frame_b = frame(20);
    let last_one = LastAction::new(click_action(), "Step one", 0.2);
    let second = policy
        .next_step(
            context("same", &ledger, &frame_b, 1, Some(&last_one)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&second), "Inner mid");
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    let parts = last_user_parts(&requests[0]);
    assert_eq!(parts.len(), 6);
    assert!(matches!(&parts[1], ChatPart::Text(text) if text.as_str() == HANDOVER_BEFORE));
    // The last step that ran was step 1, decided on frame 10.
    assert_eq!(image_color(&parts[2]), 10);
    assert!(matches!(&parts[3], ChatPart::Text(text) if text.as_str() == HANDOVER_AFTER));
    assert_eq!(image_color(&parts[5]), 20);
}

#[tokio::test]
async fn on_no_handover_after_a_step_that_did_not_run() {
    // The engine skipped the step: the flag is cleared, so the inner policy
    // takes its turn without a handover.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Inner after skip",
    )]));
    let mut policy = replay_with_growing(
        Arc::clone(&planner),
        ScriptedDecider::new(vec![pass(), covered()]),
        Some(recipe("same", vec![recipe_step("Step one", false)])),
        8,
        true,
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame_a = frame(10);
    policy
        .next_step(context("same", &ledger, &frame_a, 0, None), &recorder)
        .await
        .unwrap();
    // The engine did not carry the step out.
    policy.action_not_run();
    let frame_b = frame(20);
    let step = policy
        .next_step(context("same", &ledger, &frame_b, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "Inner after skip");
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(image_count(&requests[0]), 1);
    assert!(!last_turn_has_handover_text(&requests[0]));
}

#[tokio::test]
async fn on_no_handover_after_an_inner_step() {
    // The first inner turn gets the handover; the inner step it produced
    // leaves nothing for the next inner turn.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Inner one"),
        direct_answer("click", "Inner two"),
    ]));
    let mut policy = replay_with_growing(
        Arc::clone(&planner),
        ScriptedDecider::new(vec![pass(), covered(), covered()]),
        Some(recipe(
            "same",
            vec![
                recipe_step("Step one", false),
                recipe_step("Step two", false),
            ],
        )),
        8,
        true,
    );
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frame_a = frame(10);
    policy
        .next_step(context("same", &ledger, &frame_a, 0, None), &recorder)
        .await
        .unwrap();
    ledger.push(did("Step one"));
    let frame_b = frame(20);
    let last_one = LastAction::new(click_action(), "Step one", 0.2);
    let second = policy
        .next_step(
            context("same", &ledger, &frame_b, 1, Some(&last_one)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&second), "Inner one");
    ledger.push(did("Inner one"));
    let frame_c = frame(30);
    let last_inner = LastAction::new(click_action(), "Inner one", 0.2);
    let third = policy
        .next_step(
            context("same", &ledger, &frame_c, 2, Some(&last_inner)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&third), "Inner two");
    let requests = planner.requests();
    assert_eq!(requests.len(), 2);
    // The first inner request did carry the handover.
    let parts = last_user_parts(&requests[0]);
    assert!(matches!(&parts[1], ChatPart::Text(text) if text.as_str() == HANDOVER_BEFORE));
    assert_eq!(image_color(&parts[2]), 10);
    // The second inner request carries no new handover text.
    assert!(!last_turn_has_handover_text(&requests[1]));
}

#[tokio::test]
async fn on_with_one_image_slot_the_handover_stays_out() {
    // max_images 1 leaves no room for two pictures: the extra picture and
    // the sentences stay out.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Inner limited",
    )]));
    let mut policy = replay_with_growing(
        Arc::clone(&planner),
        ScriptedDecider::new(vec![pass(), pass()]),
        Some(recipe(
            "same",
            vec![
                recipe_step("Step one", false),
                recipe_step("Step two", false),
            ],
        )),
        1,
        true,
    );
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frame_a = frame(10);
    policy
        .next_step(context("same", &ledger, &frame_a, 0, None), &recorder)
        .await
        .unwrap();
    ledger.push(did("Step one"));
    let frame_b = frame(20);
    let last_one = LastAction::new(click_action(), "Step one", 0.2);
    policy
        .next_step(
            context("same", &ledger, &frame_b, 1, Some(&last_one)),
            &recorder,
        )
        .await
        .unwrap();
    ledger.push(did("Step two"));
    let frame_c = frame(30);
    let last_two = LastAction::new(click_action(), "Step two", 0.2);
    let third = policy
        .next_step(
            context("same", &ledger, &frame_c, 2, Some(&last_two)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&third), "Inner limited");
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(image_count(&requests[0]), 1);
    assert!(!last_turn_has_handover_text(&requests[0]));
    assert_eq!(last_user_parts(&requests[0]).len(), 3);
}

#[tokio::test]
async fn on_the_first_turn_has_nothing_to_hand_over() {
    // Without a recipe the inner policy drives turn 1; there is no recipe
    // step before it, so nothing is handed over.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Inner first",
    )]));
    let mut policy = replay_with_growing(
        Arc::clone(&planner),
        ScriptedDecider::new(vec![]),
        None,
        8,
        true,
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame_a = frame(10);
    let step = policy
        .next_step(context("same", &ledger, &frame_a, 0, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "Inner first");
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(image_count(&requests[0]), 1);
    assert!(!last_turn_has_handover_text(&requests[0]));
}

#[tokio::test]
async fn the_direct_policy_ignores_the_handover() {
    // The default trait method does nothing: the direct policy's request
    // stays a plain fresh one.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Something",
    )]));
    let mut policy = DirectPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>);
    policy.handover(core_engine::policy::Handover {
        before: Arc::new(RgbImage::new(4, 4)),
    });
    let ledger = Ledger::new();
    let frame = frame(7);
    let step = policy
        .next_step(
            context("same", &ledger, &frame, 0, None),
            &FakeRecorder::default(),
        )
        .await
        .unwrap();
    assert_eq!(target(&step), "Something");
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(image_count(&requests[0]), 1);
    assert!(!last_turn_has_handover_text(&requests[0]));
}
