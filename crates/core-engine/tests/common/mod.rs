// Each integration test binary uses a different subset of these shared fakes.
#![allow(dead_code)]
// Poisoned locks are test failures; concise unwraps make fake assertions readable.
#![allow(clippy::unwrap_used)]

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Action, Annotation, BackendError, DesktopBackend, Effort, Frame, KeyCombo, ModelError,
    MouseButton, NormPoint, Recorder, ScreenSize, TakeoverEvent, TraceEvent, WindowInfo,
};
use async_trait::async_trait;
use image::{Rgb, RgbImage};
use serde_json::Value;
use tokio::sync::broadcast;

use core_engine::{Ledger, Policy, Step, StepContext};

pub fn frame(color: u8) -> Frame {
    let mut image = RgbImage::new(16, 16);
    for pixel in image.pixels_mut() {
        *pixel = Rgb([color, color, color]);
    }
    frame_from_image(image)
}

pub fn frame_from_image(image: RgbImage) -> Frame {
    Frame {
        image: Arc::new(image),
        capture_time: Duration::ZERO,
    }
}

pub fn point() -> NormPoint {
    NormPoint::new(0.5, 0.5)
}

pub fn click(target: &str) -> Step {
    Step::Act {
        action: Action::Click {
            at: point(),
            button: MouseButton::Left,
            count: 1,
        },
        target: target.into(),
        note: None,
        risk: false,
        why_risky: String::new(),
        left: String::new(),
    }
}

/// A click step that also says what is still left, for the tests of the
/// left field.
pub fn click_with_left(target: &str, left: &str) -> Step {
    Step::Act {
        action: Action::Click {
            at: point(),
            button: MouseButton::Left,
            count: 1,
        },
        target: target.into(),
        note: None,
        risk: false,
        why_risky: String::new(),
        left: left.into(),
    }
}

pub fn type_step(text: &str) -> Step {
    Step::Act {
        action: Action::Type { text: text.into() },
        target: "text field".into(),
        note: None,
        risk: false,
        why_risky: String::new(),
        left: String::new(),
    }
}

pub fn done() -> Step {
    Step::Done {
        message: "finished".into(),
        left: String::new(),
    }
}

/// A done step that still lists something left, for the tests of the left
/// field.
pub fn done_with_left(left: &str) -> Step {
    Step::Done {
        message: "finished".into(),
        left: left.into(),
    }
}

#[derive(Debug)]
pub struct FakeBackend {
    state: Mutex<BackendState>,
    takeover: broadcast::Sender<TakeoverEvent>,
}

#[derive(Debug)]
struct BackendState {
    frame: Frame,
    color: u8,
    actions: Vec<Action>,
    change_on_action: bool,
    action_frame: Option<Frame>,
    action_frames: VecDeque<Frame>,
    capture_delay: Duration,
    type_delay: Duration,
    type_delay_after: usize,
    click_delay: Duration,
    click_error: bool,
}

impl FakeBackend {
    pub fn new(color: u8) -> Self {
        let (takeover, _) = broadcast::channel(16);
        Self {
            state: Mutex::new(BackendState {
                frame: frame(color),
                color,
                actions: Vec::new(),
                change_on_action: true,
                action_frame: None,
                action_frames: VecDeque::new(),
                capture_delay: Duration::ZERO,
                type_delay: Duration::ZERO,
                type_delay_after: 0,
                click_delay: Duration::ZERO,
                click_error: false,
            }),
            takeover,
        }
    }

    pub fn set_change_on_action(&self, changed: bool) {
        self.state.lock().unwrap().change_on_action = changed;
    }

    pub fn set_capture_delay(&self, delay: Duration) {
        self.state.lock().unwrap().capture_delay = delay;
    }

    pub fn set_frame(&self, frame: Frame) {
        self.state.lock().unwrap().frame = frame;
    }

    pub fn set_action_frame(&self, frame: Frame) {
        self.state.lock().unwrap().action_frame = Some(frame);
    }

    /// Queues frames that later actions land on, one per action, before the
    /// default flip behaviour resumes. Lets one run show several different
    /// screen changes, such as a small selection after a large page change.
    pub fn set_action_frames(&self, frames: Vec<Frame>) {
        self.state.lock().unwrap().action_frames.extend(frames);
    }

    pub fn set_type_delay(&self, delay: Duration, after: usize) {
        let mut state = self.state.lock().unwrap();
        state.type_delay = delay;
        state.type_delay_after = after;
    }

    /// Makes every click slow, so a command can be delivered while the click
    /// is still running.
    pub fn set_click_delay(&self, delay: Duration) {
        self.state.lock().unwrap().click_delay = delay;
    }

    /// Makes every click fail, so the test can check that nothing later ran.
    pub fn set_click_error(&self) {
        self.state.lock().unwrap().click_error = true;
    }

    pub fn actions(&self) -> Vec<Action> {
        self.state.lock().unwrap().actions.clone()
    }

    pub fn send_takeover(&self, event: TakeoverEvent) {
        let _ = self.takeover.send(event);
    }

    fn record(&self, action: Action) {
        let mut state = self.state.lock().unwrap();
        state.actions.push(action);
        let queued = state.action_frames.pop_front();
        if let Some(frame) = queued.or_else(|| state.action_frame.clone()) {
            state.frame = frame;
        } else if state.change_on_action {
            state.color = 255 - state.color;
            state.frame = frame(state.color);
        }
    }
}

#[async_trait]
impl DesktopBackend for FakeBackend {
    async fn capture(&self) -> Result<Frame, BackendError> {
        let delay = self.state.lock().unwrap().capture_delay;
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        Ok(self.state.lock().unwrap().frame.clone())
    }

    async fn screen_size(&self) -> Result<ScreenSize, BackendError> {
        Ok(self.state.lock().unwrap().frame.size())
    }

    async fn active_window(&self) -> Result<Option<WindowInfo>, BackendError> {
        Ok(Some(WindowInfo {
            title: "Test window".into(),
            class: "test".into(),
        }))
    }

    async fn move_pointer(&self, to: NormPoint) -> Result<(), BackendError> {
        self.record(Action::Hover { at: to });
        Ok(())
    }

    async fn click(
        &self,
        at: NormPoint,
        button: MouseButton,
        count: u8,
    ) -> Result<(), BackendError> {
        let (delay, error) = {
            let state = self.state.lock().unwrap();
            (state.click_delay, state.click_error)
        };
        self.record(Action::Click { at, button, count });
        if error {
            return Err(BackendError::Input("the click failed".into()));
        }
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        Ok(())
    }

    async fn type_text(&self, text: &str) -> Result<(), BackendError> {
        let (delay, call_index, delay_after) = {
            let state = self.state.lock().unwrap();
            let call_index = state
                .actions
                .iter()
                .filter(|action| matches!(action, Action::Type { .. }))
                .count();
            (state.type_delay, call_index, state.type_delay_after)
        };
        self.record(Action::Type { text: text.into() });
        if call_index >= delay_after && !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        Ok(())
    }

    async fn press(&self, combo: &KeyCombo) -> Result<(), BackendError> {
        self.record(Action::Press {
            combo: combo.clone(),
        });
        Ok(())
    }

    async fn scroll(&self, at: NormPoint, dx: i32, dy: i32) -> Result<(), BackendError> {
        self.record(Action::Scroll { at, dx, dy });
        Ok(())
    }

    fn takeover_events(&self) -> broadcast::Receiver<TakeoverEvent> {
        self.takeover.subscribe()
    }
}

#[derive(Debug, Default)]
pub struct FakeRecorder {
    events: Mutex<Vec<TraceEvent>>,
    frames: Mutex<Vec<(u32, Option<Annotation>)>>,
}

impl FakeRecorder {
    pub fn events(&self) -> Vec<TraceEvent> {
        self.events.lock().unwrap().clone()
    }

    pub fn frames(&self) -> Vec<(u32, Option<Annotation>)> {
        self.frames.lock().unwrap().clone()
    }
}

impl Recorder for FakeRecorder {
    fn record(&self, event: &TraceEvent) {
        self.events.lock().unwrap().push(event.clone());
    }

    fn frame(&self, tick: u32, _frame: &Frame, note: Option<&Annotation>) {
        self.frames.lock().unwrap().push((tick, note.cloned()));
    }
}

#[derive(Debug, Clone)]
pub struct PolicyCall {
    pub ledger: String,
    pub effort: Effort,
}

#[derive(Debug, Clone)]
pub struct ScriptedPolicy {
    responses: Arc<Mutex<VecDeque<Result<Step, ModelError>>>>,
    calls: Arc<Mutex<Vec<PolicyCall>>>,
    delay: Duration,
}

impl ScriptedPolicy {
    pub fn new(responses: Vec<Result<Step, String>>) -> Self {
        Self::with_errors(
            responses
                .into_iter()
                .map(|result| result.map_err(ModelError::BadResponse))
                .collect(),
        )
    }

    pub fn with_errors(responses: Vec<Result<Step, ModelError>>) -> Self {
        Self {
            responses: Arc::new(Mutex::new(responses.into())),
            calls: Arc::new(Mutex::new(Vec::new())),
            delay: Duration::ZERO,
        }
    }

    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    pub fn calls(&self) -> Vec<PolicyCall> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl Policy for ScriptedPolicy {
    fn name(&self) -> &str {
        "scripted"
    }

    fn system_prompt(&self) -> &str {
        "test policy"
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        _recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        let response = self.responses.lock().unwrap().pop_front();
        let call_index = self.calls.lock().unwrap().len();
        self.calls.lock().unwrap().push(PolicyCall {
            ledger: ctx.ledger.render(),
            effort: ctx.effort,
        });
        if call_index == 0 && !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        match response {
            Some(result) => result,
            None => Ok(done()),
        }
    }

    async fn summarize(&mut self, _lines: &[String]) -> Result<String, ModelError> {
        Ok("compact summary".into())
    }
}

#[derive(Debug)]
pub struct FakeChatModel {
    requests: Mutex<Vec<agent_types::ChatRequest>>,
    responses: Mutex<VecDeque<Result<agent_types::ChatResponse, String>>>,
}

impl FakeChatModel {
    pub fn new(responses: Vec<agent_types::ChatResponse>) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            responses: Mutex::new(
                responses
                    .into_iter()
                    .map(Ok)
                    .collect::<VecDeque<Result<_, String>>>(),
            ),
        }
    }

    pub fn from_json(values: Vec<Value>) -> Self {
        Self::new(
            values
                .into_iter()
                .map(|value| agent_types::ChatResponse {
                    text: value.to_string(),
                    json: Some(value),
                    usage: agent_types::Usage::default(),
                    latency: Duration::ZERO,
                })
                .collect(),
        )
    }

    pub fn requests(&self) -> Vec<agent_types::ChatRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait]
impl agent_types::ChatModel for FakeChatModel {
    fn name(&self) -> &str {
        "fake-chat"
    }

    async fn complete(
        &self,
        request: agent_types::ChatRequest,
    ) -> Result<agent_types::ChatResponse, ModelError> {
        self.requests.lock().unwrap().push(request);
        match self.responses.lock().unwrap().pop_front() {
            Some(Ok(response)) => Ok(response),
            Some(Err(message)) => Err(ModelError::Transport(message)),
            None => Err(ModelError::BadResponse("no fake response".into())),
        }
    }
}

pub fn json_response(value: Value) -> agent_types::ChatResponse {
    agent_types::ChatResponse {
        text: value.to_string(),
        json: Some(value),
        usage: agent_types::Usage::default(),
        latency: Duration::ZERO,
    }
}

pub fn text_a(request: &agent_types::ChatRequest) -> String {
    match &request.turns[1].parts[0] {
        agent_types::ChatPart::Text(text) => text.clone(),
        agent_types::ChatPart::Image(_) => panic!("text A was an image"),
    }
}

pub fn ledger_with(line: &str) -> Ledger {
    let mut ledger = Ledger::new();
    ledger.push(line);
    ledger
}

/// The field names of the first `required` array in `text`, in the order
/// the text writes them. Reading the list from the serialised text, not
/// from a parsed `Value`, is the point: it pins the wire order the server
/// sees.
pub fn required_fields(text: &str) -> Vec<String> {
    required_fields_from(text, 0)
}

/// Like `required_fields`, but skips past byte `from` before looking for
/// the next `required` array. The split schema has one per level.
pub fn required_fields_from(text: &str, from: usize) -> Vec<String> {
    let marker = "\"required\":[";
    let start = from
        + text[from..]
            .find(marker)
            .unwrap_or_else(|| panic!("no required list after byte {from}"))
        + marker.len();
    let end = start
        + text[start..]
            .find(']')
            .unwrap_or_else(|| panic!("the required list at {start} does not close"));
    // The arrays hold plain strings, so the slice between the brackets
    // parses as a list; this reads the order, it does not re-derive it.
    let list = format!("[{}]", &text[start..end]);
    serde_json::from_str(&list).unwrap()
}
