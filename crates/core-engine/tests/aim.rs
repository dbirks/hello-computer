// Test assertions intentionally unwrap fake model responses and scripted
// steps; the fakes below are the only models these tests talk to.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, Answer, ChatModel, ChatPart, ChatRequest, ChatRole, ChatTurn, Decider, DecisionRequest,
    DecisionResponse, Effort, ModelError, MouseButton, NormPoint, TraceEvent, Usage, WindowInfo,
};
use async_trait::async_trait;
use common::*;
use core_engine::{DirectPolicy, GrowingPolicy, Ledger, Policy, Step, StepContext};
use image::RgbImage;
use serde_json::{Value, json};

/// A decision model that answers from a script and records every request.
struct FakeDecider {
    responses: Mutex<VecDeque<Result<DecisionResponse, ModelError>>>,
    requests: Mutex<Vec<DecisionRequest>>,
}

impl FakeDecider {
    fn new(results: Vec<Result<DecisionResponse, ModelError>>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(results.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<DecisionRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl Decider for FakeDecider {
    fn name(&self) -> &str {
        "fake-decider"
    }

    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ModelError> {
        self.requests.lock().unwrap().push(request);
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::BadResponse("no scripted answer".into())))
    }
}

/// One decider answer: the target seen with this visible probability, at
/// this point, with this location confidence.
fn located(visible: f64, x: f64, y: f64, confidence: f64) -> DecisionResponse {
    let mut answers = BTreeMap::new();
    answers.insert(
        "visible".into(),
        Answer::YesNo {
            probability: visible,
        },
    );
    answers.insert(
        "where".into(),
        Answer::Locate {
            point: NormPoint::new(x, y),
            bbox: None,
            confidence,
        },
    );
    DecisionResponse {
        answers,
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

/// One planner answer with the point, text and two fill flags the test
/// needs; every other field holds its neutral value.
fn answer(action: &str, target: &str, x: i64, y: i64) -> Value {
    answer_full(action, target, x, y, "", false, false)
}

fn answer_full(
    action: &str,
    target: &str,
    x: i64,
    y: i64,
    text: &str,
    replace: bool,
    submit: bool,
) -> Value {
    json!({
        "seen": "The screen is unchanged.",
        "progress": "",
        "action": action,
        "target": target,
        "x": x,
        "y": y,
        "text": text,
        "replace": replace,
        "submit": submit,
        "risky": false
    })
}

/// What one aimed run produced: the step, every traced event, the decider
/// requests, and the picture both models saw.
struct Run {
    step: Step,
    events: Vec<TraceEvent>,
    requests: Vec<DecisionRequest>,
    image: Arc<RgbImage>,
}

/// One direct-policy run with the aim check configured the way the test
/// asks, on one scripted planner answer.
async fn run(decider: Option<Arc<FakeDecider>>, enabled: bool, planner_answer: Value) -> Run {
    let planner = Arc::new(FakeChatModel::from_json(vec![planner_answer]));
    let mut policy = DirectPolicy::new(planner).with_valen_aim(
        decider
            .as_ref()
            .map(|decider| Arc::clone(decider) as Arc<dyn Decider>),
        enabled,
    );
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = WindowInfo {
        title: "Test window".into(),
        class: "test".into(),
    };
    let recorder = FakeRecorder::default();
    let ctx = StepContext {
        goal: "test goal",
        ledger: &ledger,
        frame: &frame,
        window: Some(&window),
        tick: 7,
        last: None,
        effort: Effort::Low,
        turn_limit: None,
    };
    let step = policy.next_step(ctx, &recorder).await.unwrap();
    Run {
        step,
        events: recorder.events(),
        requests: decider
            .map(|decider| decider.requests())
            .unwrap_or_default(),
        image: Arc::clone(&frame.image),
    }
}

fn escalations(run: &Run) -> Vec<String> {
    run.events
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

fn decider_ticks(run: &Run) -> usize {
    run.events
        .iter()
        .filter(|event| matches!(event, TraceEvent::DeciderTick { .. }))
        .count()
}

/// The point of an aimed step, for the comparisons that only care where it
/// points.
fn step_point(step: &Step) -> NormPoint {
    match step {
        Step::Act { action, .. } => match action {
            Action::Click { at, .. } | Action::Hover { at, .. } | Action::Fill { at, .. } => *at,
            other => panic!("not a point action: {other:?}"),
        },
        other => panic!("not an act step: {other:?}"),
    }
}

#[tokio::test]
async fn the_point_moves_when_the_target_is_visible_and_well_located() {
    let decider = FakeDecider::new(vec![Ok(located(0.90, 0.82, 0.57, 0.90))]);
    let run = run(
        Some(Arc::clone(&decider)),
        true,
        answer("click", "Send button (1000, 555)", 800, 550),
    )
    .await;
    // The step keeps everything but the point: button, count, target.
    assert_eq!(
        run.step,
        Step::Act {
            action: Action::Click {
                at: NormPoint::new(0.82, 0.57),
                button: MouseButton::Left,
                count: 1,
            },
            target: "Send button (1000, 555)".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }
    );
    // The move is one escalation with the distance in thousandths: the two
    // differences are 20 and 20, so sqrt(800) rounds to 28. One normal
    // decider_tick carries the answers.
    assert_eq!(escalations(&run), vec!["aim_moved (28)"]);
    assert_eq!(decider_ticks(&run), 1);
    assert!(
        run.events
            .iter()
            .any(|event| matches!(event, TraceEvent::Escalation { tick: 7, .. }))
    );
    // The questions are the ones split and replay use, with the name only:
    // the brackets and the coordinates inside them are cut.
    assert_eq!(run.requests.len(), 1);
    let request = &run.requests[0];
    assert_eq!(request.questions.len(), 2);
    assert_eq!(request.questions[0].name, "visible");
    assert_eq!(
        request.questions[0].instructions,
        "Is \"Send button\" visible on the screen?"
    );
    assert_eq!(request.questions[1].name, "where");
    assert_eq!(
        request.questions[1].instructions,
        "Find \"Send button\" on the screen."
    );
    // Both models saw the same picture.
    assert!(Arc::ptr_eq(&request.image, &run.image));
}

#[tokio::test]
async fn the_thresholds_are_the_ones_the_task_names() {
    // At the lines the point moves; just under, it stays.
    let decider = FakeDecider::new(vec![
        Ok(located(0.80, 0.82, 0.57, 0.60)),
        Ok(located(0.79, 0.82, 0.57, 0.90)),
        Ok(located(0.90, 0.82, 0.57, 0.59)),
    ]);
    let answer = answer("click", "Send button (1000, 555)", 800, 550);
    let at_the_line = run(Some(Arc::clone(&decider)), true, answer.clone()).await;
    assert_eq!(escalations(&at_the_line), vec!["aim_moved (28)"]);
    let not_visible = run(Some(Arc::clone(&decider)), true, answer.clone()).await;
    assert_eq!(escalations(&not_visible), vec!["aim_kept (not_visible)"]);
    assert_eq!(step_point(&not_visible.step), NormPoint::new(0.8, 0.55));
    let low_confidence = run(Some(Arc::clone(&decider)), true, answer).await;
    assert_eq!(
        escalations(&low_confidence),
        vec!["aim_kept (low_confidence)"]
    );
    assert_eq!(step_point(&low_confidence.step), NormPoint::new(0.8, 0.55));
}

#[tokio::test]
async fn the_point_stays_when_the_decider_fails() {
    // An error of the decision model never fails the run: the planner's
    // point stays and the step goes on as it is.
    let decider = FakeDecider::new(vec![Err(ModelError::Transport(
        "the decision model is down".into(),
    ))]);
    let run = run(
        Some(Arc::clone(&decider)),
        true,
        answer("click", "Send button (1000, 555)", 800, 550),
    )
    .await;
    assert_eq!(escalations(&run), vec!["aim_kept (decider_error)"]);
    assert_eq!(decider_ticks(&run), 0);
    assert_eq!(step_point(&run.step), NormPoint::new(0.8, 0.55));
    assert_eq!(run.requests.len(), 1);
}

#[tokio::test]
async fn a_target_of_only_numbers_makes_no_call() {
    // `(800, 550)` names nothing: no question goes out, the point stays.
    let decider = FakeDecider::new(vec![]);
    let run = run(
        Some(Arc::clone(&decider)),
        true,
        answer("click", "(800, 550)", 800, 550),
    )
    .await;
    assert!(run.requests.is_empty());
    assert_eq!(escalations(&run), vec!["aim_kept (no_name)"]);
    assert_eq!(decider_ticks(&run), 0);
    assert_eq!(step_point(&run.step), NormPoint::new(0.8, 0.55));
}

#[tokio::test]
async fn a_fill_keeps_its_text_and_flags() {
    let decider = FakeDecider::new(vec![Ok(located(0.90, 0.31, 0.21, 0.85))]);
    let run = run(
        Some(Arc::clone(&decider)),
        true,
        answer_full(
            "type",
            "Subject field (300, 200)",
            300,
            200,
            "hello world",
            true,
            true,
        ),
    )
    .await;
    assert_eq!(
        run.step,
        Step::Act {
            action: Action::Fill {
                at: NormPoint::new(0.31, 0.21),
                text: "hello world".into(),
                replace: true,
                submit: true,
            },
            target: "Subject field (300, 200)".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }
    );
    // The two differences are 10 and 10, so sqrt(200) rounds to 14.
    assert_eq!(escalations(&run), vec!["aim_moved (14)"]);
}

#[tokio::test]
async fn hover_and_the_other_clicks_keep_their_kind() {
    // A hover keeps its kind at the new point.
    let decider = FakeDecider::new(vec![Ok(located(0.85, 0.41, 0.61, 0.70))]);
    let hover_run = run(
        Some(Arc::clone(&decider)),
        true,
        answer("hover", "Row 3 (400, 600)", 400, 600),
    )
    .await;
    assert_eq!(
        hover_run.step,
        Step::Act {
            action: Action::Hover {
                at: NormPoint::new(0.41, 0.61),
            },
            target: "Row 3 (400, 600)".into(),
            note: None,
            risk: false,
            why_risky: String::new(),
        }
    );
    assert_eq!(escalations(&hover_run), vec!["aim_moved (14)"]);
    // A double click keeps count 2 and the left button.
    let decider = FakeDecider::new(vec![Ok(located(0.85, 0.11, 0.21, 0.70))]);
    let double_run = run(
        Some(Arc::clone(&decider)),
        true,
        answer("double_click", "Compose button (100, 200)", 100, 200),
    )
    .await;
    assert_eq!(
        step_point(&double_run.step),
        NormPoint::new(0.11, 0.21),
        "the double click moved"
    );
    assert!(matches!(
        double_run.step,
        Step::Act {
            action: Action::Click {
                button: MouseButton::Left,
                count: 2,
                ..
            },
            ..
        }
    ));
    // A right click keeps the right button.
    let decider = FakeDecider::new(vec![Ok(located(0.85, 0.51, 0.31, 0.70))]);
    let right_run = run(
        Some(Arc::clone(&decider)),
        true,
        answer("right_click", "Delete row (500, 300)", 500, 300),
    )
    .await;
    assert!(matches!(
        right_run.step,
        Step::Act {
            action: Action::Click {
                button: MouseButton::Right,
                count: 1,
                ..
            },
            ..
        }
    ));
}

#[tokio::test]
async fn scroll_key_wait_done_and_ask_user_make_no_call() {
    // None of these takes part, even when the target names something.
    let cases: Vec<Value> = vec![
        answer("scroll_down", "Send button (100, 200)", 100, 200),
        answer("scroll_up", "Send button (100, 200)", 100, 200),
        answer_full(
            "key",
            "Send button (100, 200)",
            100,
            200,
            "ctrl+a",
            false,
            false,
        ),
        answer("wait", "Send button (100, 200)", 100, 200),
        answer("done", "Send button (100, 200)", 100, 200),
        answer("ask_user", "Send button (100, 200)", 100, 200),
    ];
    for planner_answer in cases {
        let decider = FakeDecider::new(vec![]);
        let run = run(Some(Arc::clone(&decider)), true, planner_answer).await;
        assert!(run.requests.is_empty(), "the decider was asked");
        assert!(escalations(&run).is_empty(), "an aim event was recorded");
        assert_eq!(decider_ticks(&run), 0);
    }
}

#[tokio::test]
async fn the_option_off_makes_no_call() {
    // With the option off the step is exactly the one without the check.
    let decider = FakeDecider::new(vec![]);
    let run = run(
        Some(Arc::clone(&decider)),
        false,
        answer("click", "Send button (1000, 555)", 800, 550),
    )
    .await;
    assert!(run.requests.is_empty());
    assert!(escalations(&run).is_empty());
    assert_eq!(decider_ticks(&run), 0);
    assert_eq!(step_point(&run.step), NormPoint::new(0.8, 0.55));
}

#[tokio::test]
async fn without_a_decider_the_option_stays_off() {
    // The option needs a decision model: without one nothing happens and
    // no aim event is recorded.
    let run = run(
        None,
        true,
        answer("click", "Send button (1000, 555)", 800, 550),
    )
    .await;
    assert!(run.requests.is_empty());
    assert!(escalations(&run).is_empty());
    assert_eq!(step_point(&run.step), NormPoint::new(0.8, 0.55));
}

// The growing policy aims the same way; these tests pin that the
// conversation keeps the planner's own answer while the action that is
// carried out gets Valen's point.

/// One growing-policy run with the aim check configured the way the test
/// asks: one scripted planner answer per turn, every turn on the same
/// picture. Returns the steps in order, the planner requests and the
/// traced events.
async fn run_growing(
    decider: Option<Arc<FakeDecider>>,
    enabled: bool,
    planner_answers: Vec<Value>,
) -> (Vec<Step>, Vec<ChatRequest>, Vec<TraceEvent>) {
    let turns = planner_answers.len();
    let planner = Arc::new(FakeChatModel::from_json(planner_answers));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 4)
        .with_valen_aim(
            decider
                .as_ref()
                .map(|decider| Arc::clone(decider) as Arc<dyn Decider>),
            enabled,
        );
    let ledger = Ledger::new();
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    let mut steps = Vec::with_capacity(turns);
    for tick in 7..7 + turns as u32 {
        let ctx = StepContext {
            goal: "test goal",
            ledger: &ledger,
            frame: &frame,
            window: None,
            tick,
            last: None,
            effort: Effort::Low,
            turn_limit: None,
        };
        steps.push(policy.next_step(ctx, &recorder).await.unwrap());
    }
    (steps, planner.requests(), recorder.events())
}

/// The text of one assistant turn, the way the conversation holds it.
fn assistant_text(turn: &ChatTurn) -> String {
    turn.parts
        .iter()
        .filter_map(|part| match part {
            ChatPart::Text(text) => Some(text.as_str()),
            ChatPart::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// True when an event is one of the aim check's records.
fn is_aim_event(event: &TraceEvent) -> bool {
    match event {
        TraceEvent::Escalation { reason, .. } => reason.starts_with("aim_"),
        TraceEvent::DeciderTick { .. } => true,
        _ => false,
    }
}

#[tokio::test]
async fn the_growing_action_carries_valens_point_while_the_conversation_keeps_the_planners() {
    let decider = FakeDecider::new(vec![
        Ok(located(0.90, 0.82, 0.57, 0.90)),
        Ok(located(0.90, 0.11, 0.21, 0.90)),
    ]);
    let first = answer("click", "Send button (1000, 555)", 800, 550);
    let second = answer("click", "Open menu (100, 200)", 100, 200);
    let (steps, requests, events) = run_growing(
        Some(Arc::clone(&decider)),
        true,
        vec![first.clone(), second],
    )
    .await;
    // The first action that is carried out carries Valen's point, and the
    // second turn aims the same way.
    assert_eq!(step_point(&steps[0]), NormPoint::new(0.82, 0.57));
    assert_eq!(step_point(&steps[1]), NormPoint::new(0.11, 0.21));
    let aim_moved: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } if reason.starts_with("aim_moved") => {
                Some(reason.as_str())
            }
            _ => None,
        })
        .collect();
    // The first move spans 20 and 20 thousandths, the second 10 and 10.
    assert_eq!(aim_moved, vec!["aim_moved (28)", "aim_moved (14)"]);
    // The next request keeps the planner's own answer word for word, with
    // its own point: the conversation text is the raw first answer.
    let second_request = &requests[1];
    let assistant = second_request
        .turns
        .iter()
        .find(|turn| turn.role == ChatRole::Assistant)
        .expect("no assistant turn in the next request");
    assert_eq!(assistant_text(assistant), first.to_string());
    assert!(assistant_text(assistant).contains("\"x\":800"));
}

#[tokio::test]
async fn the_growing_point_stays_when_valen_fails_or_is_unsure() {
    let answer_json = answer("click", "Send button (1000, 555)", 800, 550);
    // An error of the decision model: the planner's point stays, the run
    // does not fail.
    let decider = FakeDecider::new(vec![Err(ModelError::Transport(
        "the decision model is down".into(),
    ))]);
    let (steps, _, events) = run_growing(Some(decider), true, vec![answer_json.clone()]).await;
    assert_eq!(step_point(&steps[0]), NormPoint::new(0.8, 0.55));
    assert!(events.iter().any(|event| matches!(
        event,
        TraceEvent::Escalation { reason, .. } if reason == "aim_kept (decider_error)"
    )));
    // A location the decision model is unsure about: same story.
    let decider = FakeDecider::new(vec![Ok(located(0.90, 0.82, 0.57, 0.59))]);
    let (steps, _, events) = run_growing(Some(decider), true, vec![answer_json]).await;
    assert_eq!(step_point(&steps[0]), NormPoint::new(0.8, 0.55));
    assert!(events.iter().any(|event| matches!(
        event,
        TraceEvent::Escalation { reason, .. } if reason == "aim_kept (low_confidence)"
    )));
}

#[tokio::test]
async fn the_growing_scroll_key_and_done_never_ask_valen() {
    let cases: Vec<Value> = vec![
        answer("scroll_down", "Send button (100, 200)", 100, 200),
        answer_full(
            "key",
            "Send button (100, 200)",
            100,
            200,
            "ctrl+a",
            false,
            false,
        ),
        answer("done", "Send button (100, 200)", 100, 200),
    ];
    for planner_answer in cases {
        let decider = FakeDecider::new(vec![]);
        let (steps, _, events) =
            run_growing(Some(Arc::clone(&decider)), true, vec![planner_answer]).await;
        assert!(decider.requests().is_empty(), "the decider was asked");
        assert!(
            events.iter().all(|event| !is_aim_event(event)),
            "an aim event was recorded"
        );
        assert_eq!(steps.len(), 1);
    }
}

#[tokio::test]
async fn the_growing_option_off_makes_no_call() {
    // With the option off the step is exactly the one without the check,
    // and the conversation carries the planner's answer unchanged.
    let decider = FakeDecider::new(vec![Ok(located(0.90, 0.82, 0.57, 0.90))]);
    let planner_answer = answer("click", "Send button (1000, 555)", 800, 550);
    let (steps, _, events) = run_growing(
        Some(Arc::clone(&decider)),
        false,
        vec![planner_answer.clone()],
    )
    .await;
    assert!(decider.requests().is_empty());
    assert!(events.iter().all(|event| !is_aim_event(event)));
    assert_eq!(step_point(&steps[0]), NormPoint::new(0.8, 0.55));
}

// The answer schema of the requests: with the aim check really running —
// the option on and a decider configured — the target description tells the
// planner to name the control, never to answer a position; with the check
// off the schema is the one schema byte for byte.

/// The schema every planner request carries, on the wire with its name as
/// the server sees it, when the aim check is off: the one schema of
/// `direct`, byte for byte. Pinned here so any change to it shows up as a
/// test failure.
const SCHEMA_WITHOUT_AIM: &str = r#"next_action:{"type":"object","properties":{"seen":{"type":"string","description":"One sentence on what the screen shows and whether the last action worked."},"action":{"type":"string","enum":["click","double_click","right_click","hover","type","key","scroll_down","scroll_up","wait","done","ask_user"]},"target":{"type":"string"},"x":{"type":"integer"},"y":{"type":"integer"},"text":{"type":"string","description":"Text to type, a key combination, a final message, or a question."},"replace":{"type":"boolean","description":"For type only: select and clear the field's old text before typing. False for every other action."},"submit":{"type":"boolean","description":"For type only: press Enter after the text is typed. False for every other action."},"amount":{"type":"integer","description":"Notches to move for scroll_down or scroll_up, 1 to 15, and 0 for every other action."},"why_risky":{"type":"string","description":"For a risky action: one sentence saying exactly what will happen, with the recipient, amount or item. Otherwise empty."},"risky":{"type":"boolean"},"progress":{"type":"string","description":"A new fact worth remembering after this action, or empty."}},"required":["seen","action","target","x","y","text","replace","submit","amount","why_risky","risky","progress"],"additionalProperties":false}"#;

/// The same schema on the wire when the aim check really runs: the one
/// change is the description on `target`, word for word, and the key order
/// of everything else stays.
const SCHEMA_WITH_AIM: &str = r#"next_action:{"type":"object","properties":{"seen":{"type":"string","description":"One sentence on what the screen shows and whether the last action worked."},"action":{"type":"string","enum":["click","double_click","right_click","hover","type","key","scroll_down","scroll_up","wait","done","ask_user"]},"target":{"type":"string","description":"Short name of the control, as on the screen. Never a position."},"x":{"type":"integer"},"y":{"type":"integer"},"text":{"type":"string","description":"Text to type, a key combination, a final message, or a question."},"replace":{"type":"boolean","description":"For type only: select and clear the field's old text before typing. False for every other action."},"submit":{"type":"boolean","description":"For type only: press Enter after the text is typed. False for every other action."},"amount":{"type":"integer","description":"Notches to move for scroll_down or scroll_up, 1 to 15, and 0 for every other action."},"why_risky":{"type":"string","description":"For a risky action: one sentence saying exactly what will happen, with the recipient, amount or item. Otherwise empty."},"risky":{"type":"boolean"},"progress":{"type":"string","description":"A new fact worth remembering after this action, or empty."}},"required":["seen","action","target","x","y","text","replace","submit","amount","why_risky","risky","progress"],"additionalProperties":false}"#;

/// The schema of one request the way the server sees it: the schema name
/// and the wire text of the JSON schema, keys in the order they were
/// written.
fn schema_wire(request: &ChatRequest) -> String {
    let Some((name, schema)) = request.schema.as_ref() else {
        panic!("the request carries no schema");
    };
    format!("{name}:{}", serde_json::to_string(schema).unwrap())
}

/// One direct-policy run of the given turns on wait answers, with the aim
/// check configured the way the test asks. Returns the planner requests.
async fn run_direct_turns(
    decider: Option<Arc<FakeDecider>>,
    enabled: bool,
    turns: u32,
) -> Vec<ChatRequest> {
    let planner = Arc::new(FakeChatModel::from_json(
        (0..turns).map(|_| answer("wait", "page", 0, 0)).collect(),
    ));
    let mut policy = DirectPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>).with_valen_aim(
        decider
            .as_ref()
            .map(|decider| Arc::clone(decider) as Arc<dyn Decider>),
        enabled,
    );
    let ledger = Ledger::new();
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    for tick in 1..=turns {
        let ctx = StepContext {
            goal: "test goal",
            ledger: &ledger,
            frame: &frame,
            window: None,
            tick,
            last: None,
            effort: Effort::Low,
            turn_limit: None,
        };
        policy.next_step(ctx, &recorder).await.unwrap();
    }
    planner.requests()
}

#[tokio::test]
async fn the_direct_requests_name_the_target_when_the_aim_check_runs() {
    let decider = FakeDecider::new(vec![]);
    let requests = run_direct_turns(Some(Arc::clone(&decider)), true, 2).await;
    // The first request and the later one carry the named schema.
    assert_eq!(schema_wire(&requests[0]), SCHEMA_WITH_AIM);
    assert_eq!(schema_wire(&requests[1]), SCHEMA_WITH_AIM);
    // The description is the one source's wording, word for word.
    assert!(SCHEMA_WITH_AIM.contains(core_engine::direct::AIM_TARGET_DESCRIPTION));
}

#[tokio::test]
async fn the_direct_schema_stays_the_one_schema_when_the_aim_check_is_off() {
    let decider = FakeDecider::new(vec![]);
    let requests = run_direct_turns(Some(Arc::clone(&decider)), false, 2).await;
    assert_eq!(schema_wire(&requests[0]), SCHEMA_WITHOUT_AIM);
    assert_eq!(schema_wire(&requests[1]), SCHEMA_WITHOUT_AIM);
}

#[tokio::test]
async fn the_direct_option_on_without_a_decider_keeps_the_schema_as_today() {
    // The option needs a decision model: without one the check stays off,
    // and the schema stays the one schema byte for byte.
    let requests = run_direct_turns(None, true, 2).await;
    assert_eq!(schema_wire(&requests[0]), SCHEMA_WITHOUT_AIM);
    assert_eq!(schema_wire(&requests[1]), SCHEMA_WITHOUT_AIM);
}

#[tokio::test]
async fn the_growing_requests_name_the_target_when_the_aim_check_runs() {
    let decider = FakeDecider::new(vec![]);
    let (_, requests, _) = run_growing(
        Some(Arc::clone(&decider)),
        true,
        vec![answer("wait", "page", 0, 0), answer("wait", "page", 0, 0)],
    )
    .await;
    assert_eq!(requests.len(), 2);
    // The first request is the fresh one and the second the continuation of
    // the conversation; both carry the named schema.
    assert_eq!(requests[0].turns.len(), 2);
    assert!(requests[1].turns.len() > 2);
    assert_eq!(schema_wire(&requests[0]), SCHEMA_WITH_AIM);
    assert_eq!(schema_wire(&requests[1]), SCHEMA_WITH_AIM);
}

#[tokio::test]
async fn the_growing_schema_stays_the_one_schema_when_the_aim_check_is_off() {
    let decider = FakeDecider::new(vec![]);
    let (_, requests, _) = run_growing(
        Some(Arc::clone(&decider)),
        false,
        vec![answer("wait", "page", 0, 0), answer("wait", "page", 0, 0)],
    )
    .await;
    assert_eq!(schema_wire(&requests[0]), SCHEMA_WITHOUT_AIM);
    assert_eq!(schema_wire(&requests[1]), SCHEMA_WITHOUT_AIM);
}

#[tokio::test]
async fn the_growing_option_on_without_a_decider_keeps_the_schema_as_today() {
    let (_, requests, _) = run_growing(
        None,
        true,
        vec![answer("wait", "page", 0, 0), answer("wait", "page", 0, 0)],
    )
    .await;
    assert_eq!(schema_wire(&requests[0]), SCHEMA_WITHOUT_AIM);
    assert_eq!(schema_wire(&requests[1]), SCHEMA_WITHOUT_AIM);
}
