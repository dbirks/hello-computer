use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_types::{
    Annotation, ChatModel, ChatRequest, ChatResponse, Decider, DecisionRequest, DecisionResponse,
    Frame, ModelError, Recorder, TraceEvent, Usage,
};
use image::RgbImage;
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct FakePlanner {
    responses: Mutex<VecDeque<Result<ChatResponse, ModelError>>>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl FakePlanner {
    pub(super) fn new(responses: Vec<ChatResponse>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(responses.into_iter().map(Ok).collect()),
            requests: Mutex::new(Vec::new()),
        })
    }

    pub(super) fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl ChatModel for FakePlanner {
    fn name(&self) -> &str {
        "fake-planner"
    }

    async fn complete(&self, request: ChatRequest) -> Result<ChatResponse, ModelError> {
        self.requests.lock().unwrap().push(request.clone());
        if request.schema.is_none()
            || request
                .schema
                .as_ref()
                .is_some_and(|(name, _)| name == "goal")
        {
            return Ok(planner_response(json!({"goal": "updated goal"})));
        }
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::BadResponse("no scripted planner answer".into())))
    }
}

#[derive(Default)]
pub(super) struct FakeDecider {
    responses: Mutex<VecDeque<Result<DecisionResponse, ModelError>>>,
    requests: Mutex<Vec<DecisionRequest>>,
}

impl FakeDecider {
    pub(super) fn new(responses: Vec<DecisionResponse>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(responses.into_iter().map(Ok).collect()),
            requests: Mutex::new(Vec::new()),
        })
    }

    pub(super) fn requests(&self) -> Vec<DecisionRequest> {
        self.requests.lock().unwrap().clone()
    }

    pub(super) fn failing() -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(VecDeque::from([Err(ModelError::Transport(
                "fake decision failure".into(),
            ))])),
            requests: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait::async_trait]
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
            .unwrap_or_else(|| Err(ModelError::BadResponse("no scripted decider answer".into())))
    }
}

#[derive(Default)]
pub(super) struct FakeRecorder {
    events: Mutex<Vec<TraceEvent>>,
}

impl FakeRecorder {
    pub(super) fn events(&self) -> Vec<TraceEvent> {
        self.events.lock().unwrap().clone()
    }
}

impl Recorder for FakeRecorder {
    fn record(&self, event: &TraceEvent) {
        self.events.lock().unwrap().push(event.clone());
    }

    fn frame(&self, _tick: u32, _frame: &Frame, _note: Option<&Annotation>) {}
}

pub(super) fn planner_response(value: Value) -> ChatResponse {
    ChatResponse {
        text: value.to_string(),
        json: Some(value),
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

pub(super) fn decision(answers: Vec<(&str, agent_types::Answer)>) -> DecisionResponse {
    DecisionResponse {
        answers: answers
            .into_iter()
            .map(|(name, answer)| (name.to_owned(), answer))
            .collect::<BTreeMap<_, _>>(),
        usage: Usage::default(),
        latency: Duration::ZERO,
    }
}

pub(super) fn frame() -> Frame {
    Frame {
        image: Arc::new(RgbImage::new(2, 2)),
        capture_time: Duration::ZERO,
    }
}
