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
    }
}

pub fn done() -> Step {
    Step::Done {
        message: "finished".into(),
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
    capture_delay: Duration,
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
                capture_delay: Duration::ZERO,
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

    pub fn actions(&self) -> Vec<Action> {
        self.state.lock().unwrap().actions.clone()
    }

    pub fn send_takeover(&self, event: TakeoverEvent) {
        let _ = self.takeover.send(event);
    }

    fn record(&self, action: Action) {
        let mut state = self.state.lock().unwrap();
        state.actions.push(action);
        if state.change_on_action {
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
        self.record(Action::Click { at, button, count });
        Ok(())
    }

    async fn type_text(&self, text: &str) -> Result<(), BackendError> {
        self.record(Action::Type { text: text.into() });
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
    responses: Arc<Mutex<VecDeque<Result<Step, String>>>>,
    calls: Arc<Mutex<Vec<PolicyCall>>>,
    delay: Duration,
}

impl ScriptedPolicy {
    pub fn new(responses: Vec<Result<Step, String>>) -> Self {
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
            Some(Ok(step)) => Ok(step),
            Some(Err(message)) => Err(ModelError::BadResponse(message)),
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
