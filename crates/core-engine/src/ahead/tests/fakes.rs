//! The fake models and recorder the scenario tests run against.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use agent_types::{
    ChatModel, ChatPart, ChatRequest, ChatResponse, Decider, DecisionRequest, DecisionResponse,
    Frame, ModelError, Recorder, TraceEvent,
};
use async_trait::async_trait;
use image::RgbImage;
use serde_json::json;

use super::planner_response;

/// A chat model that answers from a script and records every request. The
/// goal restatement call (the one-field `goal` schema) is answered from
/// its own script line, so a correction test sees it without consuming a
/// planner answer.
pub(super) struct FakePlanner {
    responses: Mutex<VecDeque<Result<ChatResponse, ModelError>>>,
    restatements: Mutex<VecDeque<String>>,
    requests: Mutex<Vec<ChatRequest>>,
}

impl FakePlanner {
    pub(super) fn new(responses: Vec<ChatResponse>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(responses.into_iter().map(Ok).collect()),
            restatements: Mutex::new(VecDeque::from(["restated goal".to_owned()])),
            requests: Mutex::new(Vec::new()),
        })
    }

    /// Every request, in order.
    pub(super) fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }

    /// Only the planner answers: the `next_action` requests, without the
    /// goal restatement calls.
    pub(super) fn planner_requests(&self) -> Vec<ChatRequest> {
        self.requests()
            .into_iter()
            .filter(|request| {
                request
                    .schema
                    .as_ref()
                    .is_some_and(|(name, _)| name == "next_action")
            })
            .collect()
    }

    /// The image of one planner request, for the "asked with the new
    /// picture" checks.
    pub(super) fn request_image(&self, index: usize) -> Arc<RgbImage> {
        let request = &self.planner_requests()[index];
        request
            .turns
            .iter()
            .flat_map(|turn| &turn.parts)
            .find_map(|part| match part {
                ChatPart::Image(image) => Some(Arc::clone(image)),
                ChatPart::Text(_) => None,
            })
            .unwrap_or_else(|| Arc::new(RgbImage::new(1, 1)))
    }

    /// The prompt text of one planner answer, for the prompt checks.
    pub(super) fn prompt(&self, index: usize) -> String {
        self.planner_requests()[index]
            .turns
            .iter()
            .flat_map(|turn| &turn.parts)
            .filter_map(|part| match part {
                ChatPart::Text(text) => Some(text.as_str()),
                ChatPart::Image(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[async_trait]
impl ChatModel for FakePlanner {
    fn name(&self) -> &str {
        "fake-planner"
    }

    async fn complete(&self, request: ChatRequest) -> Result<ChatResponse, ModelError> {
        self.requests.lock().unwrap().push(request.clone());
        if request
            .schema
            .as_ref()
            .is_some_and(|(name, _)| name == "goal")
        {
            let goal = self
                .restatements
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| "restated goal".to_owned());
            return Ok(planner_response(json!({"goal": goal})));
        }
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::BadResponse("no scripted planner answer".into())))
    }
}

/// A decision model that answers from a script and records every request.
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
            .unwrap_or_else(|| Err(ModelError::BadResponse("no scripted decider answer".into())))
    }
}

/// A recorder that keeps every traced event.
#[derive(Default)]
pub(super) struct FakeRecorder {
    events: Mutex<Vec<TraceEvent>>,
}

impl FakeRecorder {
    pub(super) fn events(&self) -> Vec<TraceEvent> {
        self.events.lock().unwrap().clone()
    }

    /// The reasons of every escalation, in order.
    pub(super) fn escalations(&self) -> Vec<String> {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                TraceEvent::Escalation { reason, .. } => Some(reason),
                _ => None,
            })
            .collect()
    }
}

impl Recorder for FakeRecorder {
    fn record(&self, event: &TraceEvent) {
        self.events.lock().unwrap().push(event.clone());
    }

    fn frame(&self, _tick: u32, _frame: &Frame, _note: Option<&agent_types::Annotation>) {}
}
