// Senior-policy tests use only the scripted fakes in `common`.
#![allow(clippy::unwrap_used)]

mod common;

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, Answer, ChatModel, ChatPart, ChatRequest, ChatResponse, ChatRole, Decider,
    DecisionResponse, Effort, Frame, ModelError, MouseButton, NormPoint, TraceEvent, Usage,
};
use async_trait::async_trait;
use common::*;
use core_engine::{GrowingPolicy, LastAction, Ledger, Policy, Step, StepContext};
use serde_json::{Value, json};

/// One planner answer with the point and the target the test needs; every
/// other field holds its neutral value.
fn answer(action: &str, target: &str, x: i64, y: i64) -> Value {
    json!({
        "seen": "The screen is unchanged.",
        "progress": "",
        "action": action,
        "target": target,
        "x": x,
        "y": y,
        "text": "",
        "risky": false
    })
}

fn answer_with_risk(action: &str, target: &str, risky: bool) -> Value {
    let mut value = answer(action, target, 500, 500);
    value["risky"] = json!(risky);
    value
}

fn done_answer() -> Value {
    json!({
        "seen": "The report is read and sent.",
        "progress": "",
        "action": "done",
        "target": "",
        "x": 0,
        "y": 0,
        "text": "",
        "risky": false
    })
}

/// A senior answer whose text is not a canonical serialization, so the
/// tests can pin that the conversation keeps it word for word.
fn oddly_formatted_wait() -> ChatResponse {
    ChatResponse {
        text: "  { \"action\" : \"wait\", \"seen\" : \"waiting\", \"risky\" : false }  ".into(),
        json: Some(answer("wait", "page", 0, 0)),
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

/// The oddly formatted text the conversation must keep word for word.
const ODDLY_FORMATTED_WAIT: &str =
    "  { \"action\" : \"wait\", \"seen\" : \"waiting\", \"risky\" : false }  ";

fn context<'a>(
    ledger: &'a Ledger,
    frame: &'a Frame,
    tick: u32,
    last: Option<&'a LastAction>,
) -> StepContext<'a> {
    StepContext {
        goal: "test goal",
        ledger,
        frame,
        window: None,
        tick,
        last,
        effort: Effort::Low,
        turn_limit: Some(20),
    }
}

fn escalations(events: &[TraceEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

/// The text of every text part of a request, in order: the comparison the
/// request-identity assertions use, images left out.
fn request_text(request: &ChatRequest) -> String {
    request
        .turns
        .iter()
        .flat_map(|turn| turn.parts.iter())
        .filter_map(|part| match part {
            ChatPart::Text(text) => Some(text.as_str()),
            ChatPart::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Whether two requests are the same request: the same turns part for
/// part — text equal, images the very same Arc — and the same schema,
/// effort and token ceiling. The senior must get exactly what the planner
/// got.
fn same_request(left: &ChatRequest, right: &ChatRequest) -> bool {
    if left.turns.len() != right.turns.len()
        || left.effort != right.effort
        || left.max_tokens != right.max_tokens
        || left.schema.is_none() != right.schema.is_none()
    {
        return false;
    }
    for (left_turn, right_turn) in left.turns.iter().zip(&right.turns) {
        if left_turn.role != right_turn.role || left_turn.parts.len() != right_turn.parts.len() {
            return false;
        }
        for (left_part, right_part) in left_turn.parts.iter().zip(&right_turn.parts) {
            match (left_part, right_part) {
                (ChatPart::Text(left), ChatPart::Text(right)) => {
                    if left != right {
                        return false;
                    }
                }
                (ChatPart::Image(left), ChatPart::Image(right)) => {
                    if !Arc::ptr_eq(left, right) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
    }
    true
}

fn click_action(at: NormPoint) -> Action {
    Action::Click {
        at,
        button: MouseButton::Left,
        count: 1,
    }
}

fn wait_step() -> Step {
    Step::Act {
        action: Action::Wait { ms: 1000 },
        target: "page".into(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}

/// A decision model that records every request, for the aim test below.
struct FakeDecider {
    responses: Mutex<VecDeque<Result<DecisionResponse, ModelError>>>,
    requests: Mutex<Vec<agent_types::DecisionRequest>>,
}

impl FakeDecider {
    fn new(results: Vec<Result<DecisionResponse, ModelError>>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(results.into_iter().collect()),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<agent_types::DecisionRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl Decider for FakeDecider {
    fn name(&self) -> &str {
        "fake-decider"
    }

    async fn decide(
        &self,
        request: agent_types::DecisionRequest,
    ) -> Result<DecisionResponse, ModelError> {
        self.requests.lock().unwrap().push(request);
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::BadResponse("no scripted answer".into())))
    }
}

fn located(x: f64, y: f64) -> DecisionResponse {
    let mut answers = BTreeMap::new();
    answers.insert("visible".into(), Answer::YesNo { probability: 0.95 });
    answers.insert(
        "where".into(),
        Answer::Locate {
            point: NormPoint::new(x, y),
            bbox: None,
            confidence: 0.9,
        },
    );
    DecisionResponse {
        answers,
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}
// The rules of the turn the senior takes INSTEAD of the planner.

#[tokio::test]
async fn a_new_correction_sends_the_turn_to_the_senior_before_anyone_else() {
    // The senior answers the restatement, then the decision.
    let planner = Arc::new(FakeChatModel::from_json(vec![answer("wait", "page", 0, 0)]));
    let senior = Arc::new(FakeChatModel::new(vec![
        agent_types::ChatResponse {
            text: r#"{"goal": "the restated goal"}"#.into(),
            json: Some(json!({"goal": "the restated goal"})),
            usage: Usage::default(),
            latency: Duration::ZERO,
        },
        json_response(answer("wait", "page", 0, 0)),
    ]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let mut ledger = Ledger::new();
    ledger.push("UserUpdate: no, the other file");
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    let ctx = context(&ledger, &frame, 3, None);
    let step = policy.next_step(ctx, &recorder).await.unwrap();

    // The planner is never asked; the senior takes the whole turn.
    assert!(planner.requests().is_empty());
    let senior_requests = senior.requests();
    assert_eq!(senior_requests.len(), 2);
    // The first call is the restatement: text only, no screenshot.
    assert!(senior_requests[0].turns.iter().all(|turn| {
        !turn
            .parts
            .iter()
            .any(|part| matches!(part, ChatPart::Image(_)))
    }));
    assert!(request_text(&senior_requests[0]).contains("the other file"));
    // The second call is the decision, on the restated goal and the screen.
    assert!(request_text(&senior_requests[1]).contains("Goal now: the restated goal"));
    match &senior_requests[1]
        .turns
        .last()
        .unwrap()
        .parts
        .last()
        .unwrap()
    {
        ChatPart::Image(image) => assert!(Arc::ptr_eq(image, &frame.image)),
        ChatPart::Text(_) => panic!("the newest screenshot is not last"),
    }
    // The decision is the senior's, and one escalation marks the turn.
    assert_eq!(step, wait_step());
    let events = recorder.events();
    assert_eq!(escalations(&events), vec!["senior (correction)"]);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TraceEvent::GoalRestated { .. }))
    );
    // The conversation keeps the senior's answer word for word.
    let next = policy
        .next_step(context(&ledger, &frame, 4, None), &FakeRecorder::default())
        .await
        .unwrap();
    assert_eq!(next, wait_step());
    let planner_requests = planner.requests();
    assert_eq!(planner_requests.len(), 1);
    assert!(request_text(&planner_requests[0]).contains(&answer("wait", "page", 0, 0).to_string()));
}

#[tokio::test]
async fn an_unchanged_screen_sends_the_turn_to_the_senior() {
    let planner = Arc::new(FakeChatModel::from_json(vec![answer("wait", "page", 0, 0)]));
    let senior = Arc::new(FakeChatModel::from_json(vec![answer("wait", "page", 0, 0)]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let ledger = Ledger::new();
    let frame = frame(0);
    // The last action left the screen unchanged: the senior drives.
    let last = LastAction::new(click_action(NormPoint::new(0.5, 0.5)), "button", 0.0);
    let recorder = FakeRecorder::default();
    let step = policy
        .next_step(context(&ledger, &frame, 1, Some(&last)), &recorder)
        .await
        .unwrap();
    assert_eq!(step, wait_step());
    assert!(planner.requests().is_empty());
    assert_eq!(senior.requests().len(), 1);
    assert_eq!(escalations(&recorder.events()), vec!["senior (unchanged)"]);

    // A change above the threshold is a change: the planner drives.
    let changed = LastAction::new(click_action(NormPoint::new(0.5, 0.5)), "button", 0.5);
    let recorder = FakeRecorder::default();
    policy
        .next_step(context(&ledger, &frame, 2, Some(&changed)), &recorder)
        .await
        .unwrap();
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(senior.requests().len(), 1);
    assert!(escalations(&recorder.events()).is_empty());
}

#[tokio::test]
async fn a_done_answer_is_thrown_away_and_the_senior_gets_the_same_request() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        done_answer(),
        answer("wait", "page", 0, 0),
    ]));
    // The senior's answer text is not a canonical serialization: the
    // conversation must keep it word for word.
    let senior = Arc::new(FakeChatModel::new(vec![oddly_formatted_wait()]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let ledger = Ledger::new();
    let frame = frame(0);
    let recorder = FakeRecorder::default();

    // Turn 1: the planner says done; the senior takes the turn instead.
    let step = policy
        .next_step(context(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(step, wait_step());
    assert_eq!(escalations(&recorder.events()), vec!["senior (end)"]);
    // The senior got exactly the request the planner got.
    assert!(same_request(&planner.requests()[0], &senior.requests()[0]));

    // Turn 2: the conversation holds the senior's answer word for word,
    // and the thrown-away planner answer is nowhere in it.
    policy
        .next_step(context(&ledger, &frame, 2, None), &FakeRecorder::default())
        .await
        .unwrap();
    let second = &planner.requests()[1];
    let text = request_text(second);
    assert!(text.contains(ODDLY_FORMATTED_WAIT));
    assert!(!text.contains(&done_answer().to_string()));
    // The senior's answer is an assistant turn of its own.
    let assistant = second
        .turns
        .iter()
        .find(|turn| turn.role == ChatRole::Assistant)
        .unwrap();
    assert_eq!(assistant.parts.len(), 1);
    match &assistant.parts[0] {
        ChatPart::Text(text) => assert_eq!(text, ODDLY_FORMATTED_WAIT),
        ChatPart::Image(_) => panic!("the answer is not text"),
    }
}

#[tokio::test]
async fn the_seniors_answer_is_final_even_when_it_says_the_same() {
    // The planner ends the run; the senior says done too. The senior's
    // answer is the one that stands, word for word.
    let planner = Arc::new(FakeChatModel::from_json(vec![done_answer()]));
    let senior = Arc::new(FakeChatModel::from_json(vec![json!({
        "seen": "the senior's own done",
        "progress": "",
        "action": "done",
        "target": "",
        "x": 0,
        "y": 0,
        "text": "",
        "risky": false
    })]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let ledger = Ledger::new();
    let frame = frame(0);
    let step = policy
        .next_step(context(&ledger, &frame, 1, None), &FakeRecorder::default())
        .await
        .unwrap();
    assert_eq!(
        step,
        Step::Done {
            message: "the senior's own done".into()
        }
    );
}

// The rules of the turn where the planner was asked first.

#[tokio::test]
async fn a_risky_answer_goes_to_the_senior() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        // The engine's safety net: a click on "Send button" is risky by
        // the words alone, without any mark of the model.
        answer("click", "Send button", 500, 500),
        // The model's own mark on a target the safety net leaves alone.
        answer_with_risk("click", "Search field", true),
    ]));
    let senior = Arc::new(FakeChatModel::from_json(vec![
        answer("wait", "page", 0, 0),
        answer("wait", "page", 0, 0),
    ]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let ledger = Ledger::new();
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    policy
        .next_step(context(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    policy
        .next_step(context(&ledger, &frame, 2, None), &recorder)
        .await
        .unwrap();
    // Both turns went to the senior, and both are marked risky.
    assert_eq!(senior.requests().len(), 2);
    assert_eq!(
        escalations(&recorder.events()),
        vec!["senior (risky)", "senior (risky)"]
    );
    // The senior got exactly the requests the planner got.
    assert!(same_request(&planner.requests()[0], &senior.requests()[0]));
    assert!(same_request(&planner.requests()[1], &senior.requests()[1]));
}

#[tokio::test]
async fn a_repeated_action_goes_to_the_senior() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "Search button", 500, 500),
        answer("click", "Search button", 200, 200),
        answer("click", "SEARCH BUTTON", 200, 200),
    ]));
    let senior = Arc::new(FakeChatModel::from_json(vec![
        answer("wait", "page", 0, 0),
        answer("wait", "page", 0, 0),
    ]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let ledger = Ledger::new();
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    // Turn 1: the first proposal of the action; the planner drives.
    policy
        .next_step(context(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert!(escalations(&recorder.events()).is_empty());
    // Turn 2: the same kind on the same target, from another point: the
    // senior takes the turn.
    policy
        .next_step(context(&ledger, &frame, 2, None), &recorder)
        .await
        .unwrap();
    assert_eq!(escalations(&recorder.events()), vec!["senior (repeat)"]);
    assert!(same_request(&planner.requests()[1], &senior.requests()[0]));
    // Turn 3: the target compared without upper case: a repeat too.
    policy
        .next_step(context(&ledger, &frame, 3, None), &recorder)
        .await
        .unwrap();
    assert_eq!(
        escalations(&recorder.events()),
        vec!["senior (repeat)", "senior (repeat)"]
    );
    assert_eq!(senior.requests().len(), 2);
}

#[tokio::test]
async fn the_same_point_counts_as_a_repeat() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "row", 500, 500),
        // Another target, one hair from the same point: the same repeat.
        answer("click", "link", 505, 500),
    ]));
    let senior = Arc::new(FakeChatModel::from_json(vec![answer("wait", "page", 0, 0)]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let ledger = Ledger::new();
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    policy
        .next_step(context(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    policy
        .next_step(context(&ledger, &frame, 2, None), &recorder)
        .await
        .unwrap();
    assert_eq!(escalations(&recorder.events()), vec!["senior (repeat)"]);
}

#[tokio::test]
async fn a_repeat_after_more_than_four_steps_does_not_count() {
    // The same action returns after the window of the last four steps has
    // moved past its first copy: no repeat, the planner drives.
    let planner = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "Search button", 500, 500),
        answer("click", "tab one", 100, 100),
        answer("click", "tab two", 200, 100),
        answer("click", "tab three", 300, 100),
        answer("click", "tab four", 400, 100),
        answer("click", "Search button", 500, 500),
    ]));
    let senior = Arc::new(FakeChatModel::from_json(vec![]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let ledger = Ledger::new();
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    for tick in 1..=6 {
        policy
            .next_step(context(&ledger, &frame, tick, None), &recorder)
            .await
            .unwrap();
    }
    // The senior was never asked, and no escalation was recorded.
    assert!(senior.requests().is_empty());
    assert!(escalations(&recorder.events()).is_empty());
    // The five clicks between the two copies kept the window full: the
    // first copy left it after the fourth later step.
    assert_eq!(planner.requests().len(), 6);
}

#[tokio::test]
async fn scrolling_twice_does_not_count_as_a_repeat() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        answer("scroll_down", "list", 500, 500),
        answer("scroll_down", "list", 500, 500),
        answer("scroll_down", "list", 500, 500),
    ]));
    let senior = Arc::new(FakeChatModel::from_json(vec![]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let ledger = Ledger::new();
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    for tick in 1..=3 {
        policy
            .next_step(context(&ledger, &frame, tick, None), &recorder)
            .await
            .unwrap();
    }
    // Scrolls are left out on both sides: three identical scrolls, no
    // senior, no escalation.
    assert!(senior.requests().is_empty());
    assert!(escalations(&recorder.events()).is_empty());
}

// The failure paths: a failed senior never fails the run on its own.

#[tokio::test]
async fn a_failed_senior_keeps_the_planners_answer() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        answer("click", "Send button", 500, 500),
        answer("wait", "page", 0, 0),
    ]));
    // The senior has no answer left: its call fails.
    let senior = Arc::new(FakeChatModel::new(vec![]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let ledger = Ledger::new();
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    // The risky click stands, with the error recorded in addition.
    let step = policy
        .next_step(context(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert!(matches!(&step, Step::Act { target, .. } if target == "Send button"));
    assert_eq!(
        escalations(&recorder.events()),
        vec!["senior (risky)", "senior (error)"]
    );
    // The conversation keeps the planner's answer, not anything of the
    // senior's.
    policy
        .next_step(context(&ledger, &frame, 2, None), &FakeRecorder::default())
        .await
        .unwrap();
    let text = request_text(&planner.requests()[1]);
    assert!(text.contains(&answer("click", "Send button", 500, 500).to_string()));
    assert_eq!(senior.requests().len(), 1);
}

#[tokio::test]
async fn a_failed_senior_without_a_planner_answer_asks_the_planner() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        answer("wait", "page", 0, 0),
        answer("wait", "page", 0, 0),
    ]));
    // Both senior calls fail: the restatement and the decision.
    let senior = Arc::new(FakeChatModel::new(vec![]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let mut ledger = Ledger::new();
    ledger.push("UserUpdate: no, the other file");
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    // The correction turn: the senior was asked first and failed, so the
    // planner is asked and its answer is the turn's decision.
    let step = policy
        .next_step(context(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(step, wait_step());
    assert_eq!(
        escalations(&recorder.events()),
        vec!["senior (correction)", "senior (error)"]
    );
    // The planner was asked once, for the decision; the restatement was
    // the senior's call and failed without one.
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(senior.requests().len(), 2);
    // The conversation keeps the planner's answer.
    policy
        .next_step(context(&ledger, &frame, 2, None), &FakeRecorder::default())
        .await
        .unwrap();
    let text = request_text(&planner.requests()[1]);
    assert!(text.contains(&answer("wait", "page", 0, 0).to_string()));
}

#[tokio::test]
async fn the_run_fails_only_when_both_fail() {
    let planner = Arc::new(FakeChatModel::new(vec![]));
    let senior = Arc::new(FakeChatModel::new(vec![]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>));
    let ledger = Ledger::new();
    let frame = frame(0);
    // An unchanged screen sends the turn to the senior; both calls fail,
    // so the run fails.
    let last = LastAction::new(click_action(NormPoint::new(0.5, 0.5)), "button", 0.0);
    let error = policy
        .next_step(
            context(&ledger, &frame, 1, Some(&last)),
            &FakeRecorder::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, ModelError::BadResponse(_)), "{error}");
    assert_eq!(senior.requests().len(), 1);
    assert_eq!(planner.requests().len(), 1);
}

// The aim check refines only steps that come from the planner.

#[tokio::test]
async fn the_aim_touches_only_planner_steps() {
    let decider = FakeDecider::new(vec![Ok(located(0.8, 0.55))]);
    let planner = Arc::new(FakeChatModel::from_json(vec![
        done_answer(),
        answer("click", "Other field", 200, 200),
    ]));
    // The senior answers the end with a click of its own.
    let senior = Arc::new(FakeChatModel::from_json(vec![answer(
        "click",
        "Search field",
        500,
        500,
    )]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>))
        .with_valen_aim(Some(Arc::clone(&decider) as Arc<dyn Decider>), true);
    let ledger = Ledger::new();
    let frame = frame(0);
    // Turn 1: the senior's click is not aimed; the decider is never asked.
    let step = policy
        .next_step(context(&ledger, &frame, 1, None), &FakeRecorder::default())
        .await
        .unwrap();
    let Step::Act { action, .. } = &step else {
        panic!("the senior answered an action");
    };
    assert_eq!(
        core_engine::policy::action_point(action),
        Some(NormPoint::new(0.5, 0.5))
    );
    assert!(decider.requests().is_empty());
    // Turn 2: the planner's click is aimed; the decider moves the point.
    let step = policy
        .next_step(context(&ledger, &frame, 2, None), &FakeRecorder::default())
        .await
        .unwrap();
    let Step::Act { action, .. } = &step else {
        panic!("the planner answered an action");
    };
    assert_eq!(
        core_engine::policy::action_point(action),
        Some(NormPoint::new(0.8, 0.55))
    );
    assert_eq!(decider.requests().len(), 1);
}

// With the option off, every request, event and action is as it is today.

#[tokio::test]
async fn with_the_option_off_the_planner_drives_every_turn() {
    let planner = Arc::new(FakeChatModel::new(vec![
        // The restatement of the correction, then the decision.
        agent_types::ChatResponse {
            text: r#"{"goal": "the restated goal"}"#.into(),
            json: Some(json!({"goal": "the restated goal"})),
            usage: Usage::default(),
            latency: Duration::ZERO,
        },
        json_response(answer("wait", "page", 0, 0)),
        json_response(answer("wait", "page", 0, 0)),
    ]));
    // No senior: `with_senior(None)` is the plain policy.
    let mut policy =
        GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8).with_senior(None);
    let mut ledger = Ledger::new();
    ledger.push("UserUpdate: no, the other file");
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    // The correction turn: the restatement and the decision both come from
    // the planner, with no escalation of any kind.
    let step = policy
        .next_step(context(&ledger, &frame, 1, None), &recorder)
        .await
        .unwrap();
    assert_eq!(step, wait_step());
    assert_eq!(planner.requests().len(), 2);
    assert!(request_text(&planner.requests()[1]).contains("Goal now: the restated goal"));
    assert!(escalations(&recorder.events()).is_empty());
    // An unchanged screen is no escalation without the senior either.
    let last = LastAction::new(click_action(NormPoint::new(0.5, 0.5)), "button", 0.0);
    policy
        .next_step(
            context(&ledger, &frame, 2, Some(&last)),
            &FakeRecorder::default(),
        )
        .await
        .unwrap();
    assert!(escalations(&recorder.events()).is_empty());
    assert_eq!(planner.requests().len(), 3);
}

// The done check asks the senior when the senior's done answer stands.

#[tokio::test]
async fn the_done_check_asks_the_senior() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        done_answer(),
        answer("wait", "page", 0, 0),
    ]));
    // The senior says done to the end escalation, then goes on with a wait
    // when the check asks once more.
    let senior = Arc::new(FakeChatModel::from_json(vec![
        json!({
            "seen": "the senior's own done",
            "progress": "",
            "action": "done",
            "target": "",
            "x": 0,
            "y": 0,
            "text": "",
            "risky": false
        }),
        answer("wait", "page", 0, 0),
    ]));
    let mut policy = GrowingPolicy::new(Arc::clone(&planner) as Arc<dyn ChatModel>, 8)
        .with_senior(Some(Arc::clone(&senior) as Arc<dyn ChatModel>))
        .with_check_done(true);
    let ledger = Ledger::new();
    let frame = frame(0);
    let recorder = FakeRecorder::default();
    // A goal with several parts, so the done check takes part.
    let ctx = StepContext {
        goal: "Read the report and send it",
        ledger: &ledger,
        frame: &frame,
        window: None,
        tick: 1,
        last: None,
        effort: Effort::Low,
        turn_limit: Some(20),
    };
    let step = policy.next_step(ctx, &recorder).await.unwrap();
    // The end escalation, then the check's went-on: the wait carries on.
    assert_eq!(step, wait_step());
    let reasons = escalations(&recorder.events());
    assert!(reasons.contains(&"senior (end)".to_owned()), "{reasons:?}");
    assert!(
        reasons.contains(&"done_checked (went on)".to_owned()),
        "{reasons:?}"
    );
    // The planner was asked once; both senior calls are the end and the
    // check, and the check carries the question word for word.
    assert_eq!(planner.requests().len(), 1);
    assert_eq!(senior.requests().len(), 2);
    let check_text = request_text(&senior.requests()[1]);
    assert!(check_text.contains(core_engine::check_done::CHECK_DONE_MESSAGE));
    // The conversation keeps the senior's done answer, the question and
    // the second answer, in that order.
    policy
        .next_step(context(&ledger, &frame, 2, None), &FakeRecorder::default())
        .await
        .unwrap();
    let text = request_text(&planner.requests()[1]);
    let done_at = text
        .find("the senior's own done")
        .expect("the senior's done answer is in the conversation");
    let question_at = text
        .find(core_engine::check_done::CHECK_DONE_MESSAGE)
        .expect("the check question is in the conversation");
    let wait_at = text
        .find(&answer("wait", "page", 0, 0).to_string())
        .expect("the second answer is in the conversation");
    assert!(done_at < question_at && question_at < wait_at);
}
