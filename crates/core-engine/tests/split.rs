// Scripted model tests; unwraps are confined to test setup and assertions.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, Answer, ChatPart, Decider, DecisionRequest, DecisionResponse, Effort, Frame,
    ModelError, NormPoint, QuestionKind, Usage,
};
use async_trait::async_trait;
use common::*;
use core_engine::{LastAction, Ledger, Policy, SplitConfig, SplitPolicy, Step, StepContext};
use serde_json::{Value, json};

struct ScriptedDecider {
    results: Mutex<VecDeque<Result<DecisionResponse, ModelError>>>,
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

fn waypoint(intent: &str) -> Value {
    json!({
        "intent": intent,
        "target_hint": format!("{intent} target"),
        "expected_outcome": "the expected screen",
        "text": null,
        "key": null,
        "max_ticks": 3,
        "risky": false
    })
}

fn plan(waypoints: Vec<Value>) -> Value {
    json!({"kind": "plan", "message": null, "waypoints": waypoints})
}

fn done(message: &str) -> Value {
    json!({"kind": "done", "message": message, "waypoints": null})
}

fn ask_user(message: &str) -> Value {
    json!({"kind": "ask_user", "message": message, "waypoints": null})
}

fn decision(
    done: f64,
    blocker: f64,
    destructive: f64,
    action: &str,
    confidence: f64,
    locate_confidence: f64,
) -> DecisionResponse {
    DecisionResponse {
        answers: BTreeMap::from([
            ("done".into(), Answer::YesNo { probability: done }),
            (
                "blocker".into(),
                Answer::YesNo {
                    probability: blocker,
                },
            ),
            (
                "next_action".into(),
                Answer::Choice {
                    choice: action.into(),
                    confidence,
                    probabilities: BTreeMap::new(),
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
            (
                "destructive".into(),
                Answer::YesNo {
                    probability: destructive,
                },
            ),
        ]),
        usage: Usage::default(),
        latency: Duration::from_millis(7),
    }
}

fn click_decision() -> DecisionResponse {
    decision(0.0, 0.0, 0.0, "click", 0.9, 0.9)
}

fn done_decision() -> DecisionResponse {
    decision(0.95, 0.0, 0.0, "click", 0.9, 0.9)
}

fn context<'a>(
    ledger: &'a Ledger,
    frame: &'a Frame,
    window: &'a agent_types::WindowInfo,
    effort: Effort,
) -> StepContext<'a> {
    StepContext {
        goal: "test goal",
        ledger,
        frame,
        window: Some(window),
        tick: 4,
        last: None,
        effort,
    }
}

fn window() -> agent_types::WindowInfo {
    agent_types::WindowInfo {
        title: "Window".into(),
        class: "test".into(),
    }
}

async fn collect(
    policy: &mut SplitPolicy,
    ledger: &Ledger,
    frame: &Frame,
    window: &agent_types::WindowInfo,
    recorder: &FakeRecorder,
    maximum: usize,
) -> Vec<Step> {
    let mut steps = Vec::new();
    for _ in 0..maximum {
        let step = policy
            .next_step(context(ledger, frame, window, Effort::Low), recorder)
            .await
            .unwrap();
        let terminal = matches!(step, Step::Done { .. } | Step::AskUser { .. });
        steps.push(step);
        if terminal {
            break;
        }
    }
    steps
}

#[tokio::test]
async fn happy_path_uses_one_plan_and_a_final_planner_check() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        plan(vec![waypoint("one"), waypoint("two"), waypoint("three")]),
        done("all three are visible"),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        click_decision(),
        done_decision(),
        click_decision(),
        done_decision(),
        click_decision(),
        done_decision(),
    ]));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();

    let steps = collect(&mut policy, &ledger, &frame, &window, &recorder, 10).await;

    assert_eq!(steps.len(), 4);
    assert!(matches!(steps.last(), Some(Step::Done { .. })));
    assert!(steps.iter().all(|step| !matches!(
        step,
        Step::Act {
            action: Action::Wait { ms: 0 },
            ..
        }
    )));
    assert_eq!(planner.requests().len(), 2);
    let planner_requests = planner.requests();
    let schema = &planner_requests[0].schema.as_ref().unwrap().1;
    assert_eq!(schema["required"], json!(["kind", "message", "waypoints"]));
    assert!(schema.get("allOf").is_none());
    assert_eq!(
        schema["properties"]["waypoints"]["type"],
        json!(["array", "null"])
    );
    assert!(schema["properties"]["waypoints"].get("minItems").is_none());
    assert_eq!(
        schema["properties"]["waypoints"]["items"]["required"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
    assert_eq!(decider.requests().len(), 6);
    assert!(
        decider
            .requests()
            .iter()
            .all(|request| request.questions.len() == 5)
    );
    assert!(decider.requests().iter().all(|request| {
        request
            .questions
            .iter()
            .any(|question| matches!(question.kind, QuestionKind::Choice { .. }))
    }));
    let final_request = &planner_requests[1];
    assert!(matches!(
        final_request.turns[1].parts[2],
        ChatPart::Image(_)
    ));
    let tail = match &final_request.turns[1].parts[1] {
        ChatPart::Text(text) => text,
        ChatPart::Image(_) => panic!("tail was an image"),
    };
    assert!(tail.contains("Confirm the goal"));
    let events = recorder.events();
    let ticks = events
        .iter()
        .filter_map(|event| match event {
            agent_types::TraceEvent::DeciderTick {
                answers,
                latency_ms,
                ..
            } => Some((answers.len(), *latency_ms)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(ticks.len(), 6);
    assert!(
        ticks
            .iter()
            .all(|(answers, latency)| *answers == 5 && *latency == 7)
    );
}

#[tokio::test]
async fn little_scroll_choices_move_two_notches() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        plan(vec![waypoint("scroll")]),
        done("all done"),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        decision(0.0, 0.0, 0.0, "scroll_down_little", 0.9, 0.9),
        done_decision(),
    ]));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();

    let steps = collect(&mut policy, &ledger, &frame, &window, &recorder, 10).await;

    assert_eq!(steps.len(), 2);
    assert_eq!(
        steps[0],
        Step::Act {
            action: Action::Scroll {
                at: NormPoint::new(0.25, 0.75),
                dx: 0,
                dy: 2,
            },
            target: "scroll target".into(),
            note: None,
            risk: false,
        }
    );
    assert!(matches!(steps.last(), Some(Step::Done { .. })));

    // The decider sees both the full and the little scroll choices.
    let options = decider
        .requests()
        .first()
        .unwrap()
        .questions
        .iter()
        .find_map(|question| match &question.kind {
            QuestionKind::Choice { options } => Some(options.clone()),
            _ => None,
        })
        .unwrap();
    for name in [
        "scroll_down",
        "scroll_up",
        "scroll_down_little",
        "scroll_up_little",
    ] {
        assert!(
            options.iter().any(|(option, _)| option == name),
            "missing option {name} in {options:?}"
        );
    }
}

async fn escalation_case(
    waypoint: Value,
    first_result: Result<DecisionResponse, ModelError>,
    second_call: bool,
    second_effort: Effort,
) -> (String, usize, usize) {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        plan(vec![waypoint]),
        ask_user("Please help"),
    ]));
    let decider = Arc::new(ScriptedDecider::with_results(vec![first_result]));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    let first = policy
        .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
        .await
        .unwrap();
    if second_call {
        assert!(matches!(first, Step::Act { .. }));
        policy
            .next_step(context(&ledger, &frame, &window, second_effort), &recorder)
            .await
            .unwrap();
    } else {
        assert!(matches!(first, Step::AskUser { .. }));
    }
    let reason = recorder
        .events()
        .iter()
        .find_map(|event| match event {
            agent_types::TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .unwrap();
    (reason, planner.requests().len(), decider.requests().len())
}

#[tokio::test]
async fn escalates_for_every_reason() {
    let mut limited = waypoint("limited");
    limited["max_ticks"] = json!(1);
    let cases = vec![
        (
            "escalate",
            waypoint("escalate"),
            Ok(decision(0.0, 0.0, 0.0, "escalate", 0.9, 0.9)),
            false,
            Effort::Low,
        ),
        (
            "low_confidence",
            waypoint("low confidence"),
            Ok(decision(0.0, 0.0, 0.0, "click", 0.2, 0.9)),
            false,
            Effort::Low,
        ),
        (
            "blocker",
            waypoint("blocker"),
            Ok(decision(0.0, 0.9, 0.0, "click", 0.9, 0.9)),
            false,
            Effort::Low,
        ),
        (
            "max_ticks",
            limited,
            Ok(click_decision()),
            true,
            Effort::Low,
        ),
        (
            "effort_raised",
            waypoint("effort"),
            Ok(click_decision()),
            true,
            Effort::High,
        ),
        (
            "decider_error",
            waypoint("error"),
            Err(ModelError::Transport("boom".into())),
            false,
            Effort::Low,
        ),
    ];
    for (expected, waypoint, result, second, effort) in cases {
        let (reason, planner_calls, _) = escalation_case(waypoint, result, second, effort).await;
        assert_eq!(reason, expected);
        assert_eq!(planner_calls, 2);
    }
}

#[tokio::test]
async fn a_user_correction_replans_with_the_new_ledger() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        plan(vec![waypoint("old intent")]),
        plan(vec![waypoint("new intent")]),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        click_decision(),
        click_decision(),
    ]));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    policy
        .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
        .await
        .unwrap();
    ledger.push("UserUpdate: actually use the new target");
    policy
        .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
        .await
        .unwrap();

    let requests = planner.requests();
    assert_eq!(requests.len(), 2);
    let correction = match &requests[1].turns[1].parts[0] {
        ChatPart::Text(text) => text,
        ChatPart::Image(_) => panic!("ledger was an image"),
    };
    assert!(correction.contains("UserUpdate: actually use the new target"));
    let tail = match &requests[1].turns[1].parts[1] {
        ChatPart::Text(text) => text,
        ChatPart::Image(_) => panic!("tail was an image"),
    };
    assert!(tail.contains("Escalation reason: user_correction"));
    assert!(decider.requests()[1].state.contains("new intent"));
}

#[tokio::test]
async fn planner_call_cap_returns_the_decider_error() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        plan(vec![waypoint("one")]),
        plan(vec![waypoint("two")]),
    ]));
    let decider = Arc::new(ScriptedDecider::with_results(vec![
        Err(ModelError::Transport("first".into())),
        Err(ModelError::Transport("second".into())),
    ]));
    let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    let result = policy
        .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
        .await;
    assert!(matches!(result, Err(ModelError::Transport(message)) if message == "second"));
    assert_eq!(planner.requests().len(), 2);
    assert_eq!(decider.requests().len(), 2);
    assert_eq!(
        recorder
            .events()
            .iter()
            .filter(|event| matches!(event, agent_types::TraceEvent::Escalation { .. }))
            .count(),
        2
    );
}

#[tokio::test]
async fn typed_text_and_risk_come_from_the_planner_and_decider() {
    let mut typed = waypoint("type something");
    typed["text"] = json!("text from the planner");
    let planner = Arc::new(FakeChatModel::from_json(vec![plan(vec![typed])]));
    let decider = Arc::new(ScriptedDecider::new(vec![decision(
        0.0, 0.0, 0.0, "type", 0.9, 0.9,
    )]));
    let mut policy = SplitPolicy::new(planner, decider, SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    let step = policy
        .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
        .await
        .unwrap();
    assert!(matches!(
        step,
        Step::Act { action: Action::Type { text }, .. } if text == "text from the planner"
    ));

    for (planner_risk, decider_risk, expected) in
        [(true, 0.0, true), (false, 1.0, true), (false, 0.0, false)]
    {
        let mut waypoint = waypoint("risk");
        waypoint["risky"] = json!(planner_risk);
        let planner = Arc::new(FakeChatModel::from_json(vec![plan(vec![waypoint])]));
        let decider = Arc::new(ScriptedDecider::new(vec![decision(
            0.0,
            0.0,
            decider_risk,
            "click",
            0.9,
            0.9,
        )]));
        let mut policy = SplitPolicy::new(planner, decider, SplitConfig::default());
        let step = policy
            .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
            .await
            .unwrap();
        assert!(matches!(step, Step::Act { risk, .. } if risk == expected));
    }
}

#[tokio::test]
async fn a_single_completed_waypoint_is_confirmed_without_a_wait() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        plan(vec![waypoint("already done")]),
        done("confirmed"),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![done_decision()]));
    let mut policy = SplitPolicy::new(planner.clone(), decider, SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    let step = policy
        .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::Done { .. }));
    let requests = planner.requests();
    assert_eq!(requests.len(), 2);
    let ChatPart::Image(image) = &requests[1].turns[1].parts[2] else {
        panic!("planner screenshot was not an image");
    };
    assert!(Arc::ptr_eq(image, &frame.image));
}

#[tokio::test]
async fn planner_ledger_zone_is_prefix_stable() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        plan(vec![waypoint("one")]),
        ask_user("corrected?"),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![click_decision()]));
    let mut policy = SplitPolicy::new(planner.clone(), decider, SplitConfig::default());
    let recorder = FakeRecorder::default();
    let mut ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    policy
        .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
        .await
        .unwrap();
    ledger.push("UserUpdate: a correction");
    policy
        .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
        .await
        .unwrap();
    let requests = planner.requests();
    let first = text_a(&requests[0]);
    let second = text_a(&requests[1]);
    assert!(
        second.starts_with(&first),
        "{first:?} is not a prefix of {second:?}"
    );
}

#[tokio::test]
async fn cap_uses_the_best_answer_for_escalations() {
    for (blocker, confidence) in [(0.9, 0.9), (0.0, 0.2)] {
        let planner = Arc::new(FakeChatModel::from_json(vec![
            plan(vec![waypoint("first")]),
            plan(vec![waypoint("second")]),
        ]));
        let decider = Arc::new(ScriptedDecider::new(vec![
            decision(0.0, blocker, 0.0, "click", confidence, 0.9),
            decision(0.0, blocker, 0.0, "click", confidence, 0.9),
        ]));
        let mut policy = SplitPolicy::new(planner.clone(), decider.clone(), SplitConfig::default());
        let recorder = FakeRecorder::default();
        let ledger = Ledger::new();
        let frame = frame(0);
        let window = window();
        let step = policy
            .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
            .await
            .unwrap();
        assert!(matches!(step, Step::Act { .. }));
        assert_eq!(planner.requests().len(), 2);
        assert_eq!(decider.requests().len(), 2);
    }
}

#[tokio::test]
async fn location_confidence_only_gates_point_actions() {
    for action in ["type", "key", "wait"] {
        let mut waypoint = waypoint(action);
        if action == "type" {
            waypoint["text"] = json!("planner text");
        }
        if action == "key" {
            waypoint["key"] = json!("ctrl+a");
        }
        let planner = Arc::new(FakeChatModel::from_json(vec![plan(vec![waypoint])]));
        let decider = Arc::new(ScriptedDecider::new(vec![decision(
            0.0, 0.0, 0.0, action, 0.9, 0.01,
        )]));
        let mut policy = SplitPolicy::new(planner, decider, SplitConfig::default());
        let recorder = FakeRecorder::default();
        let ledger = Ledger::new();
        let frame = frame(0);
        let window = window();
        let step = policy
            .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
            .await
            .unwrap();
        assert!(matches!(step, Step::Act { .. }));
    }

    let planner = Arc::new(FakeChatModel::from_json(vec![
        plan(vec![waypoint("click")]),
        ask_user("help"),
    ]));
    let decider = Arc::new(ScriptedDecider::new(vec![decision(
        0.0, 0.0, 0.0, "click", 0.9, 0.01,
    )]));
    let mut policy = SplitPolicy::new(planner, decider, SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    let step = policy
        .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
        .await
        .unwrap();
    assert!(matches!(step, Step::AskUser { .. }));
}

#[tokio::test]
async fn decider_state_includes_refined_change_and_tries() {
    let planner = Arc::new(FakeChatModel::from_json(vec![plan(vec![waypoint("one")])]));
    let decider = Arc::new(ScriptedDecider::new(vec![
        click_decision(),
        click_decision(),
    ]));
    let mut policy = SplitPolicy::new(planner, decider.clone(), SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    policy
        .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
        .await
        .unwrap();
    let last = LastAction::new(Action::Wait { ms: 1 }, "wait", 0.002);
    policy
        .next_step(
            StepContext {
                goal: "test goal",
                ledger: &ledger,
                frame: &frame,
                window: Some(&window),
                tick: 5,
                last: Some(&last),
                effort: Effort::Low,
            },
            &recorder,
        )
        .await
        .unwrap();
    let requests = decider.requests();
    assert!(requests[0].state.contains("Waypoint tries: 0"));
    assert!(requests[1].state.contains("Waypoint tries: 1"));
    assert!(requests[1].state.contains("Screen changed: yes (0.002)"));
}

#[tokio::test]
async fn empty_plan_is_rejected_in_rust() {
    let planner = Arc::new(FakeChatModel::from_json(vec![json!({
        "kind": "plan",
        "message": null,
        "waypoints": []
    })]));
    let decider = Arc::new(ScriptedDecider::new(vec![]));
    let mut policy = SplitPolicy::new(planner, decider, SplitConfig::default());
    let recorder = FakeRecorder::default();
    let ledger = Ledger::new();
    let frame = frame(0);
    let window = window();
    let result = policy
        .next_step(context(&ledger, &frame, &window, Effort::Low), &recorder)
        .await;
    assert!(matches!(result, Err(ModelError::BadResponse(_))));
}
