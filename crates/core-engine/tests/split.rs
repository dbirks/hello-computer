// Scripted model tests; unwraps are confined to test setup and assertions.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, Answer, ChatPart, Decider, DecisionRequest, DecisionResponse, Effort, Frame, KeyCombo,
    ModelError, MouseButton, NormPoint, Usage,
};
use async_trait::async_trait;
use common::*;
use core_engine::{
    DirectPolicy, LastAction, Ledger, Policy, SplitConfig, SplitPolicy, Step, StepContext,
};
use serde_json::{Value, json};

/// The exact follow-up sentences appended to the DirectPolicy prompt. The
/// test pins them so the split prompt cannot drift from the direct one.
const FOLLOW_UP_SENTENCES: &str = "In `then` you may list up to four follow-up steps that can be done without looking at the screen again; each has one action and one visible target, plus `expect` (what must be visible before doing it), `risky`, and `text` or `amount` when the action needs them. Only list follow-ups you are sure of; filling several visible fields of a form one after the other is a good example. An empty `then` list is fine.";

struct ScriptedDecider {
    results: Mutex<std::collections::VecDeque<Result<DecisionResponse, ModelError>>>,
    requests: Mutex<Vec<DecisionRequest>>,
}

impl ScriptedDecider {
    fn new(responses: Vec<DecisionResponse>) -> Self {
        Self::with_results(responses.into_iter().map(Ok).collect())
    }

    fn with_results(results: Vec<Result<DecisionResponse, ModelError>>) -> Self {
        Self {
            results: Mutex::new(results.into()),
            requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<DecisionRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl Decider for ScriptedDecider {
    fn name(&self) -> &str {
        "scripted-decider"
    }

    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ModelError> {
        self.requests.lock().unwrap().push(request);
        self.results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::BadResponse("no scripted decision".into())))
    }
}

/// One planner answer: the DirectPolicy fields plus `then`.
fn answer(action: &str, then: Value) -> Value {
    json!({
        "seen": "screen sentence",
        "progress": "",
        "action": action,
        "target": "target",
        "x": 100,
        "y": 200,
        "text": "",
        "risky": false,
        "then": then
    })
}

fn click_answer(then: Value) -> Value {
    answer("click", then)
}

fn done_answer() -> Value {
    answer("done", json!(null))
}

fn ask_answer() -> Value {
    answer("ask_user", json!(null))
}

/// One follow-up item. The planner never supplies coordinates: the decider
/// locates the target for actions that use a point.
fn follow_up(action: &str, target: &str) -> Value {
    json!({
        "action": action,
        "target": target,
        "text": "",
        "amount": null,
        "replace": false,
        "submit": false,
        "expect": format!("{target} is ready"),
        "risky": false
    })
}

fn risky_follow_up(action: &str, target: &str) -> Value {
    let mut item = follow_up(action, target);
    item["risky"] = json!(true);
    item
}

/// One decider answer. `where` points at (0.25, 0.75), far from the planner's
/// (0.1, 0.2), so a test can tell which point was used.
fn decision(
    expect: f64,
    blocker: f64,
    destructive: f64,
    locate_confidence: f64,
) -> DecisionResponse {
    DecisionResponse {
        answers: BTreeMap::from([
            (
                "expect".into(),
                Answer::YesNo {
                    probability: expect,
                },
            ),
            (
                "blocker".into(),
                Answer::YesNo {
                    probability: blocker,
                },
            ),
            (
                "destructive".into(),
                Answer::YesNo {
                    probability: destructive,
                },
            ),
            (
                "where".into(),
                Answer::Locate {
                    point: NormPoint::new(0.25, 0.75),
                    bbox: None,
                    confidence: locate_confidence,
                },
            ),
        ]),
        usage: Usage::default(),
        latency: Duration::from_millis(7),
    }
}

fn pass() -> DecisionResponse {
    decision(1.0, 0.0, 0.0, 1.0)
}

fn window() -> agent_types::WindowInfo {
    agent_types::WindowInfo {
        title: "Window".into(),
        class: "test".into(),
    }
}

fn ctx<'a>(
    ledger: &'a Ledger,
    frame: &'a Frame,
    window: &'a agent_types::WindowInfo,
    tick: u32,
    last: Option<&'a LastAction>,
) -> StepContext<'a> {
    StepContext {
        goal: "test goal",
        ledger,
        frame,
        window: Some(window),
        tick,
        last,
        effort: Effort::Low,
        turn_limit: None,
    }
}

/// A click last action that changed half the screen: the change gate passes.
fn changed_click() -> LastAction {
    LastAction::new(
        Action::Click {
            at: NormPoint::new(0.1, 0.2),
            button: MouseButton::Left,
            count: 1,
        },
        "target",
        0.5,
    )
}

/// A click last action that changed nothing.
fn dead_click() -> LastAction {
    LastAction::new(
        Action::Click {
            at: NormPoint::new(0.1, 0.2),
            button: MouseButton::Left,
            count: 1,
        },
        "target",
        0.0,
    )
}

/// A type last action: the engine cannot measure its change reliably, so the
/// gate must not drop follow-ups for it.
fn typed() -> LastAction {
    LastAction::new(Action::Type { text: "hi".into() }, "target", 0.0)
}

fn escalations(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            agent_types::TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

fn decider_ticks(recorder: &FakeRecorder) -> Vec<(usize, u64)> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            agent_types::TraceEvent::DeciderTick {
                answers,
                latency_ms,
                ..
            } => Some((answers.len(), *latency_ms)),
            _ => None,
        })
        .collect()
}

fn text_a(request: &agent_types::ChatRequest) -> String {
    match &request.turns[1].parts[0] {
        ChatPart::Text(text) => text.clone(),
        ChatPart::Image(_) => panic!("text A was an image"),
    }
}

fn text_b(request: &agent_types::ChatRequest) -> String {
    match &request.turns[1].parts[1] {
        ChatPart::Text(text) => text.clone(),
        ChatPart::Image(_) => panic!("text B was an image"),
    }
}

fn act_point(step: &Step) -> Option<NormPoint> {
    match step {
        Step::Act { action, .. } => core_engine::policy::action_point(action),
        _ => None,
    }
}

fn question_names(request: &DecisionRequest) -> Vec<String> {
    request
        .questions
        .iter()
        .map(|question| question.name.clone())
        .collect()
}

fn type_follow_up(target: &str, text: &str) -> Value {
    let mut item = follow_up("type", target);
    item["text"] = json!(text);
    item
}

#[tokio::test]
async fn all_follow_ups_run_with_one_planner_call_per_step() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        click_answer(json!([
            type_follow_up("the reply field", "Noon works"),
            follow_up("click", "the Send button"),
        ])),
        done_answer(),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![pass(), pass()]));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();

    // Tick 1: the planner's own first action runs at once, with its own point
    // and no decider call.
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(planner.requests().len(), 1);
    assert!(decider.requests().is_empty());
    assert!(matches!(
        &step,
        Step::Act { action, .. } if action == &Action::Click {
            at: NormPoint::from_thousandths(100.0, 200.0),
            button: MouseButton::Left,
            count: 1
        }
    ));

    // Tick 2: the first follow-up runs after one decider check, no planner
    // call. The fill carries the planner's text and runs at the decider's
    // point, because a fill uses a point like a click.
    let last = changed_click();
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 1);
    assert!(matches!(
        &step,
        Step::Act { action, .. } if action == &Action::Fill {
            at: NormPoint::new(0.25, 0.75),
            text: "Noon works".into(),
            replace: false,
            submit: false
        }
    ));
    assert_eq!(
        question_names(&decider.requests()[0]),
        ["expect", "blocker", "where"]
    );

    // Tick 3: the second follow-up runs at Valen's point, not the planner's.
    let last = typed();
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 3, Some(&last)), &recorder)
        .await
        .unwrap();
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(decider.requests().len(), 2);
    assert_eq!(
        act_point(&step),
        Some(NormPoint::new(0.25, 0.75)),
        "the follow-up must click at the decider's point"
    );
    assert_eq!(
        question_names(&decider.requests()[1]),
        ["expect", "blocker", "where", "destructive"]
    );

    // Tick 4: no follow-ups left, so one normal planner call ends the run.
    let last = changed_click();
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 4, Some(&last)), &recorder)
        .await
        .unwrap();
    assert_eq!(planner.requests().len(), 2);
    assert_eq!(decider.requests().len(), 2);
    assert!(matches!(step, Step::Done { message } if message == "screen sentence"));

    // One DeciderTick per Valen call, no escalations on the happy path.
    assert_eq!(decider_ticks(&recorder), [(4, 7), (4, 7)]);
    assert!(escalations(&recorder).is_empty());
    assert_eq!(
        recorder
            .events()
            .iter()
            .filter(|event| matches!(event, agent_types::TraceEvent::PlannerRequest { .. }))
            .count(),
        2
    );
    assert_eq!(
        recorder
            .events()
            .iter()
            .filter(|event| matches!(event, agent_types::TraceEvent::PlannerResponse { .. }))
            .count(),
        2
    );
}

/// Runs one doubt case: the planner answers with an action plus one
/// follow-up, then the second tick hits the doubt and must fall back with
/// exactly one planner call.
/// The replan calls among the model's requests. The restatement call after a
/// correction carries the "goal" schema; the planner calls carry
/// "next_action", so this counts the replans alone.
fn replan_calls(planner: &FakeChatModel) -> usize {
    planner
        .requests()
        .iter()
        .filter(|request| {
            request
                .schema
                .as_ref()
                .is_some_and(|(name, _)| name == "next_action")
        })
        .count()
}

async fn doubt_case(
    follow_up: Value,
    last: Option<LastAction>,
    correction: bool,
    decider_result: Result<DecisionResponse, ModelError>,
) -> (Vec<String>, usize, usize) {
    // A correction also makes the one restatement call, which sits in the
    // queue between the two replan calls.
    let mut values = vec![click_answer(json!([follow_up]))];
    if correction {
        values.push(json!({"goal": "the restated goal"}));
    }
    values.push(ask_answer());
    let planner = Arc::new(FakeChatModel::from_json(values));
    let decider = Arc::new(ScriptedDecider::with_results(vec![decider_result]));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    if correction {
        ledger.push("UserUpdate: actually use the new target");
    }
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 2, last.as_ref()), &recorder)
        .await
        .unwrap();
    // The fallback step must come from the planner, not the decider.
    assert!(matches!(step, Step::AskUser { .. }));
    (
        escalations(&recorder),
        replan_calls(&planner),
        decider.requests().len(),
    )
}

/// One doubt case for the fallback table below.
struct DoubtCase {
    reason: &'static str,
    result: Result<DecisionResponse, ModelError>,
    last: Option<LastAction>,
    correction: bool,
    follow_up: Value,
    /// How many decider calls the case allows before the doubt fires.
    decider_calls: usize,
}

#[tokio::test]
async fn each_doubt_falls_back_with_exactly_one_planner_call() {
    let click = follow_up("click", "the target");
    let cases = vec![
        DoubtCase {
            reason: "expectation_not_met",
            result: Ok(decision(0.5, 0.0, 0.0, 1.0)),
            last: Some(changed_click()),
            correction: false,
            follow_up: click.clone(),
            decider_calls: 1,
        },
        DoubtCase {
            reason: "blocker",
            result: Ok(decision(1.0, 0.8, 0.0, 1.0)),
            last: Some(changed_click()),
            correction: false,
            follow_up: click.clone(),
            decider_calls: 1,
        },
        DoubtCase {
            reason: "destructive_control",
            result: Ok(decision(1.0, 0.0, 0.9, 1.0)),
            last: Some(changed_click()),
            correction: false,
            follow_up: click.clone(),
            decider_calls: 1,
        },
        DoubtCase {
            reason: "low_location_confidence",
            result: Ok(decision(1.0, 0.0, 0.0, 0.3)),
            last: Some(changed_click()),
            correction: false,
            follow_up: click.clone(),
            decider_calls: 1,
        },
        DoubtCase {
            reason: "decider_error",
            result: Err(ModelError::Transport("boom".into())),
            last: Some(changed_click()),
            correction: false,
            follow_up: click.clone(),
            decider_calls: 1,
        },
        DoubtCase {
            reason: "action_changed_nothing",
            result: Ok(pass()),
            last: Some(dead_click()),
            correction: false,
            follow_up: click.clone(),
            decider_calls: 0,
        },
        DoubtCase {
            reason: "previous_action_not_run",
            result: Ok(pass()),
            last: None,
            correction: false,
            follow_up: click.clone(),
            decider_calls: 0,
        },
        DoubtCase {
            reason: "risky_follow_up",
            result: Ok(pass()),
            last: Some(changed_click()),
            correction: false,
            follow_up: risky_follow_up("click", "the Send button"),
            decider_calls: 0,
        },
        DoubtCase {
            reason: "user_correction",
            result: Ok(pass()),
            last: Some(changed_click()),
            correction: true,
            follow_up: click,
            decider_calls: 0,
        },
    ];
    for case in cases {
        let DoubtCase {
            reason,
            result,
            last,
            correction,
            follow_up,
            decider_calls,
        } = case;
        let (reasons, planner_calls, decider_got) =
            doubt_case(follow_up, last, correction, result).await;
        assert_eq!(
            reasons,
            vec![reason],
            "one escalation, with the right reason"
        );
        assert_eq!(planner_calls, 2, "reason {reason}: exactly one replan call");
        assert_eq!(decider_got, decider_calls, "reason {reason}");
    }
}

#[tokio::test]
async fn a_risky_follow_up_is_never_executed_and_everything_after_it_goes() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        click_answer(json!([
            risky_follow_up("click", "the Send button"),
            follow_up("click", "the Cancel button"),
        ])),
        click_answer(json!([])),
        done_answer(),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![]));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();

    // Tick 1: the planner's own first action.
    policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();

    // Tick 2: the risky follow-up is dropped before any decider call, and the
    // planner looks again on the same screenshot.
    let last = changed_click();
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert!(
        decider.requests().is_empty(),
        "a risky follow-up never reaches the decider"
    );
    assert_eq!(escalations(&recorder), ["risky_follow_up"]);

    // Tick 3: the follow-up after the risky one is gone too; without it the
    // step goes straight back to the planner, never to the decider.
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 3, Some(&last)), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 3);
    assert!(decider.requests().is_empty());
}

#[tokio::test]
async fn a_correction_drops_the_remaining_follow_ups() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        click_answer(json!([
            follow_up("click", "the old target"),
            follow_up("click", "another old target"),
        ])),
        json!({"goal": "reach the target and confirm it"}),
        click_answer(json!([])),
        done_answer(),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![pass()]));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frame = frame(0);
    let window = window();

    policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    ledger.push("UserUpdate: actually use the new target");

    // The correction drops both follow-ups without a decider call, makes the
    // one restatement call, and one planner call sees the new ledger line.
    let last = changed_click();
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }));
    // So far: the first replan, the restatement, and the replan on the new
    // ledger line.
    assert_eq!(planner.requests().len(), 3);
    assert!(decider.requests().is_empty());
    assert_eq!(escalations(&recorder), ["user_correction"]);
    // The restatement call sits between the two replan calls.
    assert_eq!(
        planner.requests()[1]
            .schema
            .as_ref()
            .map(|(name, _)| name.as_str()),
        Some("goal")
    );
    assert!(
        text_a(&planner.requests()[2]).contains("UserUpdate: actually use the new target"),
        "the replan must see the correction"
    );
    // The restated goal is shown directly under the goal and the updates.
    assert!(
        text_a(&planner.requests()[2]).contains("Goal now: reach the target and confirm it"),
        "the replan must see the restated goal"
    );

    // Tick 3: the old follow-ups are gone; the step goes to the planner, and
    // no second restatement happens for the same corrections.
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 3, Some(&last)), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 4);
    assert!(decider.requests().is_empty());

    // The goal and ledger zone stays a stable prefix across the calls: the
    // restated goal is appended after the updates, never before them.
    let first = text_a(&planner.requests()[0]);
    let second = text_a(&planner.requests()[2]);
    assert!(
        second.starts_with(&first),
        "{first:?} is not a prefix of {second:?}"
    );
}

#[tokio::test]
async fn a_split_step_without_corrections_keeps_the_old_calls_and_prompts() {
    // One scripted answer and one call: a restatement call would find the
    // queue empty and fail the step, so the Done proves there was none. The
    // goal and ledger zone stays byte for byte the old one: the "Goal now"
    // line only exists after a correction.
    let planner = Arc::new(FakeChatModel::from_json(vec![done_answer()]));
    let mut policy = SplitPolicy::new(
        planner.clone(),
        Arc::new(ScriptedDecider::new(vec![])),
        SplitConfig::default(),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(
        text_a(&planner.requests()[0]),
        "Goal: test goal\n\nSo far:\nNothing yet."
    );
    assert!(
        !recorder
            .events()
            .iter()
            .any(|event| matches!(event, agent_types::TraceEvent::GoalRestated { .. })),
        "a run without corrections never restates the goal"
    );
}

#[tokio::test]
async fn done_and_ask_user_come_only_from_the_planner() {
    // A plan with no follow-ups ends only through a planner call.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        click_answer(json!([])),
        ask_answer(),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![]));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    let last = changed_click();
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::AskUser { .. }));
    assert_eq!(planner.requests().len(), 2);
    assert!(decider.requests().is_empty());
    assert!(escalations(&recorder).is_empty());

    // A done answer with stray follow-ups ignores them: done ends the plan.
    let planner = Arc::new(FakeChatModel::from_json(vec![answer(
        "done",
        json!([follow_up("click", "a stray follow-up")]),
    )]));
    let decider = Arc::new(ScriptedDecider::new(vec![]));
    let mut policy = SplitPolicy::new(planner, decider, SplitConfig::default());
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
}

#[tokio::test]
async fn worst_case_is_one_planner_call_per_step() {
    // The planner always answers with an action and two follow-ups; the
    // decider alternates between passing, failing and erroring. No step may
    // ever make more than one planner call or one decider call.
    let planner = Arc::new(FakeChatModel::from_json(
        (0..12)
            .map(|_| {
                click_answer(json!([
                    follow_up("click", "the first target"),
                    follow_up("click", "the second target"),
                ]))
            })
            .collect(),
    ));
    let results: Vec<Result<DecisionResponse, ModelError>> = (0..12)
        .map(|index| match index % 3 {
            0 => Ok(pass()),
            1 => Ok(decision(0.1, 0.0, 0.0, 1.0)),
            _ => Err(ModelError::Transport("boom".into())),
        })
        .collect();
    let decider = Arc::new(ScriptedDecider::with_results(results));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();

    for tick in 1..=9u32 {
        let planner_before = planner.requests().len();
        let decider_before = decider.requests().len();
        let last = changed_click();
        let step = policy
            .next_step(ctx(&ledger, &frame, &window, tick, Some(&last)), &recorder)
            .await
            .unwrap();
        assert!(matches!(step, Step::Act { .. }));
        assert!(
            planner.requests().len() - planner_before <= 1,
            "tick {tick} replanned twice"
        );
        assert!(
            decider.requests().len() - decider_before <= 1,
            "tick {tick} made two decider calls"
        );
    }
    // The run keeps going: both limits held across every kind of outcome.
    assert!(planner.requests().len() >= 4);
    assert!(decider.requests().len() >= 4);
}

#[tokio::test]
async fn typing_is_not_gated_by_the_change_fraction() {
    // The engine cannot measure a reliable change for typing, so a follow-up
    // after a type action runs on the decider check alone.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        click_answer(json!([follow_up("click", "the target")])),
        done_answer(),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![pass()]));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 2, Some(&typed())), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Act { .. }));
    assert_eq!(decider.requests().len(), 1);
    assert!(escalations(&recorder).is_empty());
}

#[tokio::test]
async fn a_wait_with_no_target_runs_with_the_expectation_only() {
    // A wait carries no target, so the decider is asked only about the
    // expectation; there is nothing to cover or locate.
    let mut wait = follow_up("wait", "the screen");
    wait["target"] = json!("");
    let planner = Arc::new(FakeChatModel::from_json(vec![
        click_answer(json!([wait])),
        done_answer(),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![pass()]));
    let mut policy = SplitPolicy::new(planner, decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    let last = changed_click();
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    assert!(matches!(
        step,
        Step::Act {
            action: Action::Wait { .. },
            ..
        }
    ));
    assert_eq!(question_names(&decider.requests()[0]), ["expect"]);
    assert!(escalations(&recorder).is_empty());

    // Every other action still needs a target.
    let mut click = follow_up("click", "the target");
    click["target"] = json!("");
    let planner = Arc::new(FakeChatModel::from_json(vec![click_answer(json!([click]))]));
    let decider = Arc::new(ScriptedDecider::new(vec![]));
    let mut policy = SplitPolicy::new(planner, decider, SplitConfig::default());
    let result = policy
        .next_step(
            ctx(&ledger, &frame, &window, 1, None),
            &FakeRecorder::default(),
        )
        .await;
    assert!(matches!(
        result,
        Err(ModelError::BadResponse(message)) if message.contains("target cannot be empty")
    ));
}

#[tokio::test]
async fn malformed_planner_answers_are_rejected() {
    let mut missing_then = click_answer(json!(null));
    missing_then.as_object_mut().unwrap().remove("then");
    let mut bad_key = follow_up("key", "the target");
    bad_key["text"] = json!("not a key combo");
    let mut empty_expect = follow_up("click", "the target");
    empty_expect["expect"] = json!("   ");
    let cases = vec![
        (missing_then, "missing field then"),
        (
            click_answer(json!(
                (0..5)
                    .map(|i| follow_up("click", &format!("t{i}")))
                    .collect::<Vec<_>>()
            )),
            "at most 4 follow-ups",
        ),
        (
            click_answer(json!([{
                "action": "click",
                "target": "t",
                "text": "",
                "amount": null,
                "replace": false,
                "submit": false,
                "risky": false
            }])),
            "missing field expect",
        ),
        (
            click_answer(json!([follow_up("done", "t")])),
            "cannot end the run",
        ),
        (
            click_answer(json!([follow_up("type", "t")])),
            "requires non-empty text",
        ),
        (click_answer(json!([bad_key])), "invalid key combo"),
        (
            click_answer(json!([empty_expect])),
            "expect cannot be empty",
        ),
    ];
    for (answer, needle) in cases {
        let planner = Arc::new(FakeChatModel::from_json(vec![answer]));
        let decider = Arc::new(ScriptedDecider::new(vec![]));
        let mut policy = SplitPolicy::new(planner, decider, SplitConfig::default());
        let recorder = FakeRecorder::default();
        let ledger = Ledger::new();
        let frame = frame(0);
        let window = window();
        let result = policy
            .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
            .await;
        match result {
            Err(ModelError::BadResponse(message)) => {
                assert!(
                    message.contains(needle),
                    "expected an error mentioning {needle:?}, got {message:?}"
                );
            }
            other => panic!("expected an error mentioning {needle:?}, got {other:?}"),
        }
    }
}

/// Runs one follow-up through two ticks; returns the follow-up step and the
/// decider request that gated it.
async fn follow_up_step(
    item: Value,
    decision_response: DecisionResponse,
) -> (Step, DecisionRequest) {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        click_answer(json!([item])),
        done_answer(),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![decision_response]));
    let mut policy = SplitPolicy::new(planner, decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    let last = changed_click();
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    (step, decider.requests().remove(0))
}

#[tokio::test]
async fn follow_ups_use_the_planner_payload_and_the_valen_point() {
    // A scroll follows the decider's point and the planner's amount.
    let mut scroll = follow_up("scroll_down", "the list");
    scroll["amount"] = json!(3);
    let (step, _) = follow_up_step(scroll, pass()).await;
    match step {
        Step::Act {
            action: Action::Scroll { at, dx, dy },
            ..
        } => {
            assert_eq!((at.x, at.y), (0.25, 0.75));
            assert_eq!((dx, dy), (0, 3));
        }
        other => panic!("expected a scroll, got {other:?}"),
    }

    // A scroll without an amount uses the DirectPolicy default of 5 notches.
    let (step, _) = follow_up_step(follow_up("scroll_up", "the list"), pass()).await;
    match step {
        Step::Act {
            action: Action::Scroll { dy, .. },
            ..
        } => assert_eq!(dy, -5),
        other => panic!("expected a scroll, got {other:?}"),
    }

    // A wait ignores the amount and uses the DirectPolicy default of
    // 1000 ms, exactly as the single-model policy does.
    let mut wait = follow_up("wait", "the screen");
    wait["amount"] = json!(250);
    let (step, _) = follow_up_step(wait, pass()).await;
    match step {
        Step::Act {
            action: Action::Wait { ms },
            ..
        } => assert_eq!(ms, 1000),
        other => panic!("expected a wait, got {other:?}"),
    }

    // A scroll amount outside 1 to 15 falls back to the DirectPolicy
    // default of five notches, exactly as the single-model policy does.
    let mut out_of_range = follow_up("scroll_down", "the list");
    out_of_range["amount"] = json!(20);
    let (step, _) = follow_up_step(out_of_range, pass()).await;
    match step {
        Step::Act {
            action: Action::Scroll { dy, .. },
            ..
        } => assert_eq!(dy, 5),
        other => panic!("expected a scroll, got {other:?}"),
    }

    // A key press carries the planner's combination, parsed once.
    let mut key = follow_up("key", "the field");
    key["text"] = json!("ctrl+a");
    let (step, _) = follow_up_step(key, pass()).await;
    match step {
        Step::Act {
            action: Action::Press { combo },
            ..
        } => assert_eq!(combo, "ctrl+a".parse::<KeyCombo>().unwrap()),
        other => panic!("expected a key press, got {other:?}"),
    }

    // A hover uses the decider's point.
    let (step, _) = follow_up_step(follow_up("hover", "the row"), pass()).await;
    match step {
        Step::Act {
            action: Action::Hover { at },
            ..
        } => assert_eq!((at.x, at.y), (0.25, 0.75)),
        other => panic!("expected a hover, got {other:?}"),
    }

    // A fill follows the decider's point, which replaces the placeholder,
    // and carries the planner's text, replace and submit flags.
    let mut fill = type_follow_up("the field", "Copper Hymn");
    fill["replace"] = json!(true);
    fill["submit"] = json!(true);
    let (step, _) = follow_up_step(fill, pass()).await;
    match step {
        Step::Act {
            action:
                Action::Fill {
                    at,
                    text,
                    replace,
                    submit,
                },
            ..
        } => {
            assert_eq!((at.x, at.y), (0.25, 0.75));
            assert_eq!(text, "Copper Hymn");
            assert!(replace);
            assert!(submit);
        }
        other => panic!("expected a fill, got {other:?}"),
    }
}

#[tokio::test]
async fn decider_questions_match_the_follow_up_action() {
    // Clicks also get the destructive question; only point actions get a
    // locate question. A fill uses a point like a click, and gets the
    // destructive question only when it submits; key and wait get the two
    // yes/no checks.
    let mut key = follow_up("key", "the field");
    key["text"] = json!("ctrl+a");
    let mut filling = type_follow_up("t", "text");
    filling["replace"] = json!(true);
    let mut submitting = type_follow_up("t", "text");
    submitting["replace"] = json!(true);
    submitting["submit"] = json!(true);
    let cases = vec![
        (
            follow_up("click", "the target"),
            vec!["expect", "blocker", "where", "destructive"],
        ),
        (follow_up("hover", "t"), vec!["expect", "blocker", "where"]),
        (
            type_follow_up("t", "text"),
            vec!["expect", "blocker", "where"],
        ),
        (filling, vec!["expect", "blocker", "where"]),
        (
            submitting,
            vec!["expect", "blocker", "where", "destructive"],
        ),
        (key, vec!["expect", "blocker"]),
        (
            follow_up("scroll_down", "t"),
            vec!["expect", "blocker", "where"],
        ),
        (follow_up("wait", "t"), vec!["expect", "blocker"]),
    ];
    for (item, expected) in cases {
        let (step, request) = follow_up_step(item.clone(), pass()).await;
        assert!(matches!(step, Step::Act { .. }), "{item:?} should run");
        assert_eq!(question_names(&request), expected);
    }

    // The request carries the goal, the target and the expectation.
    let (step, request) = follow_up_step(follow_up("click", "the target"), pass()).await;
    assert!(matches!(step, Step::Act { .. }));
    assert!(request.state.contains("test goal"));
    assert!(request.state.contains("the target"));
    assert!(request.state.contains("is ready"));
}

#[tokio::test]
async fn thresholds_come_from_split_config() {
    assert_eq!(
        SplitConfig::default(),
        SplitConfig {
            expect_threshold: 0.7,
            blocker_threshold: 0.5,
            locate_threshold: 0.6,
            risk_threshold: 0.5,
        }
    );

    // Borderline answers pass when the thresholds are lower, and the run
    // clicks at the decider's point.
    let config = SplitConfig {
        expect_threshold: 0.3,
        blocker_threshold: 0.9,
        locate_threshold: 0.5,
        risk_threshold: 0.9,
    };
    let planner = Arc::new(FakeChatModel::from_json(vec![
        click_answer(json!([follow_up("click", "the target")])),
        done_answer(),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![decision(0.5, 0.8, 0.8, 0.7)]));
    let mut policy = SplitPolicy::new(planner, decider, config);
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    let last = changed_click();
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 2, Some(&last)), &recorder)
        .await
        .unwrap();
    assert_eq!(
        act_point(&step),
        Some(NormPoint::new(0.25, 0.75)),
        "all four thresholds pass at these values"
    );
    assert!(escalations(&recorder).is_empty());
}

/// The exact DirectPolicy system prompt, pinned byte for byte. If this test
/// fails, the single-model policy changed and the split policy must be
/// reviewed with it.
const DIRECT_PROMPT: &str = r#"You operate a Linux desktop for a user. Each turn you see the goal, what has happened so far, and one current screenshot. Choose the single next action.

- Judge from the screenshot, not from what you expected to happen.
- If something covers what you need, such as a cookie banner or popup, deal with it first.
- "type" fills a text field: x and y point at it and "text" is typed there. "replace" clears the old text first; "submit" presses Enter after.
- Some controls appear only when the pointer is over their row or card. Hover to reveal them.
- If an action did not work, try a different way instead of repeating it.
- Use "done" only when the screenshot shows the goal is met. Use "ask_user" only for something only the user can know or decide. Details like an address, name, amount or password come from the goal or screen, never a guess; if missing, look first and use "ask_user" only if you cannot find it.
- Mark "risky" when the action sends, deletes, pays for or submits something that is hard to undo.
- For "scroll_down" or "scroll_up", "amount" is notches; one notch is about 120 pixels, so 1 or 2 suits a short list and 8 to 10 a long page.

Coordinates run from 0 to 1000 on both axes, with 0,0 at the top left. Point at the centre of the target."#;

/// The exact DirectPolicy answer schema, pinned the same way.
fn direct_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "seen": {
                "type": "string",
                "description": "One sentence on what the screen shows and whether the last action worked."
            },
            "action": {
                "type": "string",
                "enum": ["click", "double_click", "right_click", "hover", "type", "key", "scroll_down", "scroll_up", "wait", "done", "ask_user"]
            },
            "target": { "type": "string" },
            "x": { "type": "integer" },
            "y": { "type": "integer" },
            "text": {
                "type": "string",
                "description": "Text to type, a key combination, a final message, or a question."
            },
            "replace": {
                "type": "boolean",
                "description": "For type only: select and clear the field's old text before typing. False for every other action."
            },
            "submit": {
                "type": "boolean",
                "description": "For type only: press Enter after the text is typed. False for every other action."
            },
            "amount": {
                "type": "integer",
                "description": "Notches to move for scroll_down or scroll_up, 1 to 15, and 0 for every other action."
            },
            "why_risky": {
                "type": "string",
                "description": "For a risky action: one sentence saying exactly what will happen, with the recipient, amount or item. Otherwise empty."
            },
            "risky": { "type": "boolean" },
            "progress": {
                "type": "string",
                "description": "A new fact worth remembering after this action, or empty."
            }
        },
        "required": ["seen", "action", "target", "x", "y", "text", "replace", "submit", "amount", "why_risky", "risky", "progress"],
        "additionalProperties": false
    })
}

/// The exact split schema: the pinned direct schema plus `then`, which is
/// pushed after `progress`. The follow-up items carry the direct answer's
/// action fields, minus the planner's own coordinates, progress note and
/// risk sentence, plus `expect`, which leads the item before the action
/// it gates.
fn split_schema_expected() -> Value {
    let mut schema = direct_schema();
    schema["properties"]["then"] = json!({
        "type": ["array", "null"],
        "maxItems": 4,
        "items": {
            "type": "object",
            "properties": {
                "expect": {
                    "type": "string",
                    "description": "What must be visible on the screen before this follow-up runs."
                },
                "action": {
                    "type": "string",
                    "enum": ["click", "double_click", "right_click", "hover", "type", "key", "scroll_down", "scroll_up", "wait"]
                },
                "target": { "type": "string" },
                "text": {
                    "type": "string",
                    "description": "Text to type, a key combination, a final message, or a question."
                },
                "replace": {
                    "type": "boolean",
                    "description": "For type only: select and clear the field's old text before typing. False for every other action."
                },
                "submit": {
                    "type": "boolean",
                    "description": "For type only: press Enter after the text is typed. False for every other action."
                },
                "amount": {
                    "type": "integer",
                    "description": "Notches to move for scroll_down or scroll_up, 1 to 15, and 0 for every other action."
                },
                "risky": { "type": "boolean" }
            },
            "required": ["expect", "action", "target", "text", "replace", "submit", "amount", "risky"],
            "additionalProperties": false
        }
    });
    schema["required"]
        .as_array_mut()
        .unwrap()
        .push(json!("then"));
    schema
}

#[tokio::test]
async fn split_reuses_the_direct_prompt_layout_and_schema() {
    // The pins first: the direct prompt and schema are exactly as they were.
    assert_eq!(core_engine::direct::SYSTEM_PROMPT, DIRECT_PROMPT);

    let ledger = ledger_with("Did: click \"target\". Screen changed.");
    let frame = frame(0);
    let window = window();
    let last = changed_click();
    // DirectPolicy answers with its own ten-field schema, which has no
    // `then`; SplitPolicy answers with the same fields plus `then`. Both must
    // produce the same step and the same request apart from the schema.
    let mut direct_answer = click_answer(json!(null));
    direct_answer.as_object_mut().unwrap().remove("then");
    let direct_concrete = Arc::new(FakeChatModel::from_json(vec![direct_answer]));
    let split_concrete = Arc::new(FakeChatModel::from_json(vec![click_answer(json!(null))]));
    let mut direct = DirectPolicy::new(direct_concrete.clone());
    let mut split = SplitPolicy::new(
        split_concrete.clone(),
        Arc::new(ScriptedDecider::new(vec![])),
        SplitConfig::default(),
    );

    // The split prompt is the direct prompt plus the follow-up sentences.
    assert_eq!(direct.system_prompt(), DIRECT_PROMPT);
    assert!(
        split.system_prompt().starts_with(DIRECT_PROMPT),
        "the split prompt must start with the direct prompt, exactly"
    );
    assert_eq!(
        split.system_prompt(),
        format!("{DIRECT_PROMPT}\n\n{FOLLOW_UP_SENTENCES}")
    );

    // Same answer, same step: the main action parses identically.
    let direct_recorder = FakeRecorder::default();
    let split_recorder = FakeRecorder::default();
    let direct_step = direct
        .next_step(
            ctx(&ledger, &frame, &window, 1, Some(&last)),
            &direct_recorder,
        )
        .await
        .unwrap();
    let split_step = split
        .next_step(
            ctx(&ledger, &frame, &window, 1, Some(&last)),
            &split_recorder,
        )
        .await
        .unwrap();
    assert_eq!(direct_step, split_step);

    // Same layout: identical goal and ledger zone, identical volatile tail,
    // the same screenshot, effort and token ceiling.
    let direct_request = &direct_concrete.requests()[0];
    let split_request = &split_concrete.requests()[0];
    assert_eq!(text_a(direct_request), text_a(split_request));
    assert_eq!(text_b(direct_request), text_b(split_request));
    let ChatPart::Image(direct_image) = &direct_request.turns[1].parts[2] else {
        panic!("direct screenshot was not an image");
    };
    let ChatPart::Image(split_image) = &split_request.turns[1].parts[2] else {
        panic!("split screenshot was not an image");
    };
    assert!(Arc::ptr_eq(direct_image, split_image));
    assert_eq!(direct_request.effort, split_request.effort);
    assert_eq!(direct_request.max_tokens, split_request.max_tokens);
    assert_eq!(direct_request.turns[0].role, split_request.turns[0].role,);

    // The schemas are the pinned ones; the split one adds only `then`.
    let (direct_name, direct_schema_value) = direct_request.schema.as_ref().unwrap();
    let (split_name, split_schema_value) = split_request.schema.as_ref().unwrap();
    assert_eq!(direct_name, split_name);
    assert_eq!(direct_schema_value, &direct_schema());
    assert_eq!(split_schema_value, &split_schema_expected());

    // The recorded prompts are the two system prompts over the same zones.
    let direct_prompt = trace_prompt(&direct_recorder);
    let split_prompt = trace_prompt(&split_recorder);
    assert_eq!(
        direct_prompt,
        format!(
            "{DIRECT_PROMPT}\n\n{}\n\n{}",
            text_a(direct_request),
            text_b(direct_request)
        )
    );
    assert_eq!(
        split_prompt,
        format!(
            "{}\n\n{}\n\n{}",
            split.system_prompt(),
            text_a(split_request),
            text_b(split_request)
        )
    );
}

#[tokio::test]
async fn the_split_parser_keeps_why_risky_and_still_accepts_old_answers() {
    let ledger = ledger_with("");
    let frame = frame(0);
    let window = window();
    let recorder = FakeRecorder::default();

    // The planner's risk sentence travels with the step.
    let mut with_reason = click_answer(json!([]));
    let object = with_reason.as_object_mut().unwrap();
    object.insert("risky".to_owned(), json!(true));
    object.insert(
        "why_risky".to_owned(),
        json!("This sends the invoice to accounting@example.com."),
    );
    let planner = Arc::new(FakeChatModel::from_json(vec![with_reason, done_answer()]));
    let mut policy = SplitPolicy::new(
        planner,
        Arc::new(ScriptedDecider::new(vec![])),
        SplitConfig::default(),
    );
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(
        step,
        Step::Act {
            action: Action::Click {
                at: NormPoint::new(0.1, 0.2),
                button: MouseButton::Left,
                count: 1,
            },
            target: "target".into(),
            note: None,
            risk: true,
            why_risky: "This sends the invoice to accounting@example.com.".into(),
        }
    );

    // An old answer without the field still parses, with an empty reason.
    let old = click_answer(json!([]));
    let planner = Arc::new(FakeChatModel::from_json(vec![old, done_answer()]));
    let mut policy = SplitPolicy::new(
        planner,
        Arc::new(ScriptedDecider::new(vec![])),
        SplitConfig::default(),
    );
    let step = policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    match step {
        Step::Act { why_risky, .. } => assert!(why_risky.is_empty()),
        other => panic!("expected an action, got {other:?}"),
    }

    // A follow-up that repeats the field is accepted: the direct parser
    // owns the field set, and the sentence simply rides along unused,
    // because a risky follow-up never runs.
    let mut item = follow_up("click", "the target");
    item.as_object_mut()
        .unwrap()
        .insert("why_risky".to_owned(), json!("This clicks the target."));
    let (step, _) = follow_up_step(item, pass()).await;
    assert!(
        matches!(
            step,
            Step::Act {
                action: Action::Click { .. },
                ..
            }
        ),
        "expected a click, got {step:?}"
    );
}

fn trace_prompt(recorder: &FakeRecorder) -> String {
    recorder
        .events()
        .iter()
        .find_map(|event| match event {
            agent_types::TraceEvent::PlannerRequest { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .unwrap()
}

/// The order the split request body writes its top-level fields: `seen`
/// first, then the action fields, then `progress` — the note for the next
/// turn, true once the action is done — and `then` last.
const TOP_LEVEL_ORDER: [&str; 13] = [
    "seen",
    "action",
    "target",
    "x",
    "y",
    "text",
    "replace",
    "submit",
    "amount",
    "why_risky",
    "risky",
    "progress",
    "then",
];

/// The order each follow-up item writes its fields: `expect`, the visible
/// state that gates the action, first, then the action and its fields.
const FOLLOW_UP_ORDER: [&str; 8] = [
    "expect", "action", "target", "text", "replace", "submit", "amount", "risky",
];

/// The split request body's order, checked in the serialised text rather
/// than the `Value`: `seen` first, `progress` last before `then`, and
/// inside each follow-up item `expect` before the action it gates.
#[tokio::test]
async fn the_split_request_body_writes_seen_first_and_progress_last() {
    let planner = Arc::new(FakeChatModel::from_json(vec![click_answer(json!([]))]));
    let mut policy = SplitPolicy::new(
        planner.clone(),
        Arc::new(ScriptedDecider::new(vec![])),
        SplitConfig::default(),
    );
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    policy
        .next_step(ctx(&ledger, &frame, &window, 1, None), &recorder)
        .await
        .unwrap();
    let body = serde_json::to_string(&planner.requests()[0].schema.as_ref().unwrap().1).unwrap();

    // Every key is searched as `"key":` so the entries of the `required`
    // arrays, which carry the same names without a colon, cannot match.
    let mut written_at = 0;
    for field in TOP_LEVEL_ORDER {
        let at = body
            .find(&format!("\"{field}\":"))
            .unwrap_or_else(|| panic!("the body does not write {field}"));
        assert!(
            at > written_at,
            "{field} is written at byte {at}, out of order"
        );
        written_at = at;
    }
    // Inside the follow-up item schema every item key appears once, after
    // the `items` marker; `expect` must lead it.
    let items = body.find("\"items\":").unwrap();
    let mut written_at = items;
    for field in FOLLOW_UP_ORDER {
        let at = items
            + body[items..]
                .find(&format!("\"{field}\":"))
                .unwrap_or_else(|| panic!("the follow-up does not write {field}"));
        assert!(
            at > written_at,
            "{field} is written at byte {at}, out of order"
        );
        written_at = at;
    }
    // Each level's `required` list matches its property order: the
    // follow-up's is the first list in the text, inside `then`, and the
    // top-level one the last, after every nested object.
    assert_eq!(
        required_fields_from(&body, items),
        FOLLOW_UP_ORDER,
        "the follow-up required list"
    );
    let last_list = body.rfind("\"required\":[").unwrap();
    assert_eq!(
        required_fields_from(&body, last_list),
        TOP_LEVEL_ORDER,
        "the top-level required list"
    );
}

#[tokio::test]
async fn the_split_tail_carries_the_same_turn_line_as_direct() {
    // Both policies share one helper, so the split tail starts with the
    // exact turn line, warning at the threshold turn, and the system
    // prompt still says nothing about turns.
    let planner = Arc::new(FakeChatModel::from_json(vec![click_answer(json!(null))]));
    let mut split = SplitPolicy::new(
        planner.clone(),
        Arc::new(ScriptedDecider::new(vec![])),
        SplitConfig::default(),
    );
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    let recorder = FakeRecorder::default();
    split
        .next_step(
            StepContext {
                goal: "test goal",
                ledger: &ledger,
                frame: &frame,
                window: Some(&window),
                tick: 11,
                last: None,
                effort: Effort::Low,
                turn_limit: Some(14),
            },
            &recorder,
        )
        .await
        .unwrap();
    let text_b = match &planner.requests()[0].turns[1].parts[1] {
        ChatPart::Text(text) => text.clone(),
        ChatPart::Image(_) => panic!("the tail was an image"),
    };
    assert!(
        text_b.starts_with(
            "Turn 12 of 14. Few turns remain: finish, or ask the user for what is missing.\n"
        ),
        "{text_b:?}"
    );
    assert!(!split.system_prompt().contains("Turn "));
}
