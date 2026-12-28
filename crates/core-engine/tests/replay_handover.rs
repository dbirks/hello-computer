// Handover tests: the recipe hands its last screen to the inner policy.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::{Action, ChatModel, ChatPart, ChatRequest, MouseButton, NormPoint};
use common::*;
use core_engine::{GrowingPolicy, LastAction, Ledger, Policy, ReplayPolicy};
use replay_support::*;

/// The two sentences a handover request carries, exact as in `growing.rs`.
const HANDOVER_BEFORE: &str = "The last steps came from a saved recipe of a run that finished such a task. Nobody has checked yet whether the last one took effect. The screen just before it:";
const HANDOVER_AFTER: &str = "The screen now, after that step, follows below. Compare the two, also small things such as a count. If the step took effect, do not do it again. If it did not, do it again.";
/// What a recipe that is over for good says; a pause says only [`HANDOVER_AFTER`].
const HANDOVER_OVER: &str = "The screen now, after that step, follows below. Compare the two, also small things such as a count. If the step took effect, do not do it again. If it did not, do it again. Then go through the user's goal part by part: in \"progress\", write which parts these steps have done and which parts are still open.";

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
            ChatPart::Text(text) if text.as_str() == HANDOVER_BEFORE || text.starts_with(HANDOVER_AFTER)
        )
    })
}

/// A replay policy with a growing inner policy, as the hosts build it: the
/// partner comes from the one function that builds the growing policy.
fn replay_with_growing(
    planner: Arc<FakeChatModel>,
    decider: Arc<ScriptedDecider>,
    recipe: Option<core_engine::replay::Recipe>,
    max_images: usize,
) -> ReplayPolicy {
    ReplayPolicy::new(
        Arc::clone(&planner) as Arc<dyn ChatModel>,
        decider,
        recipe,
        Box::new(GrowingPolicy::new(
            Arc::clone(&planner) as Arc<dyn ChatModel>,
            max_images,
        )),
    )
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
    assert!(matches!(&parts[3], ChatPart::Text(text) if text.as_str() == HANDOVER_OVER));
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
async fn on_the_first_doubt_hands_over_after_the_second_look() {
    // Valen is unsure about step 2: one second look, then the inner policy
    // takes the pause turn with the handover of the last recipe decision.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Inner mid",
    )]));
    let mut policy = replay_with_growing(
        Arc::clone(&planner),
        ScriptedDecider::new(vec![pass(), covered(), covered()]),
        Some(recipe(
            "same",
            vec![
                recipe_step("Step one", false),
                recipe_step("Step two", false),
                recipe_step("Step three", false),
            ],
        )),
        8,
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
    assert_eq!(target(&second), "Step two");
    let wait = last_from_step(&second, 0.0);
    let paused = policy
        .next_step(
            context("same", &ledger, &frame_b, 2, Some(&wait)),
            &recorder,
        )
        .await
        .unwrap();
    assert_eq!(target(&paused), "Inner mid");
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    let parts = last_user_parts(&requests[0]);
    // Goal zone, the first sentence, the handover picture of the second
    // look (frame 20), the second sentence, the volatile tail, this picture.
    assert_eq!(parts.len(), 6);
    assert!(matches!(&parts[0], ChatPart::Text(_)));
    assert!(matches!(&parts[1], ChatPart::Text(text) if text.as_str() == HANDOVER_BEFORE));
    assert_eq!(image_color(&parts[2]), 20);
    assert!(matches!(&parts[3], ChatPart::Text(text) if text.as_str() == HANDOVER_AFTER));
    assert!(matches!(&parts[4], ChatPart::Text(text) if text.starts_with("Window:")));
    assert_eq!(image_color(&parts[5]), 20);
    assert_eq!(image_count(&requests[0]), 2);
}

#[tokio::test]
async fn on_a_refused_recipe_step_hands_over() {
    // The engine refused the recipe's step: the recipe ends at that moment
    // and the first planner request already carries the handover picture.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Inner after refusal",
    )]));
    let mut policy = replay_with_growing(
        Arc::clone(&planner),
        ScriptedDecider::new(vec![pass()]),
        Some(recipe("same", vec![recipe_step("Step one", false)])),
        8,
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame_a = frame(10);
    policy
        .next_step(context("same", &ledger, &frame_a, 0, None), &recorder)
        .await
        .unwrap();
    // The engine refuses the recipe's own step.
    policy.action_refused();
    let frame_b = frame(20);
    let step = policy
        .next_step(context("same", &ledger, &frame_b, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(target(&step), "Inner after refusal");
    let requests = planner.requests();
    assert_eq!(requests.len(), 1);
    let parts = last_user_parts(&requests[0]);
    assert!(matches!(&parts[1], ChatPart::Text(text) if text.as_str() == HANDOVER_BEFORE));
    assert_eq!(image_color(&parts[2]), 10);
    assert!(matches!(&parts[3], ChatPart::Text(text) if text.as_str() == HANDOVER_OVER));
    assert_eq!(image_color(&parts[5]), 20);
}

#[tokio::test]
async fn on_a_skipped_step_retries_without_handing_over() {
    // The engine skipped the recipe step: the recipe retries it rather than
    // handing over a picture for an action that did not run.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer(
        "click",
        "Inner after skip",
    )]));
    let mut policy = replay_with_growing(
        Arc::clone(&planner),
        ScriptedDecider::new(vec![pass(), pass()]),
        Some(recipe("same", vec![recipe_step("Step one", false)])),
        8,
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
    assert_eq!(target(&step), "Step one");
    assert!(planner.requests().is_empty());
}

#[tokio::test]
async fn on_no_handover_after_an_inner_step() {
    // The recipe is finished after its one step, so the first inner turn
    // gets the handover; the inner step leaves nothing for the next one.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Inner one"),
        direct_answer("click", "Inner two"),
    ]));
    let mut policy = replay_with_growing(
        Arc::clone(&planner),
        ScriptedDecider::new(vec![pass()]),
        Some(recipe("same", vec![recipe_step("Step one", false)])),
        8,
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
    let mut policy =
        replay_with_growing(Arc::clone(&planner), ScriptedDecider::new(vec![]), None, 8);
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
