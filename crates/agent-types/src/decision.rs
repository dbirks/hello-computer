//! A fast model that answers a batch of closed questions about one screenshot.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use async_trait::async_trait;
use image::RgbImage;
use serde::{Deserialize, Serialize};

use crate::{
    ModelError,
    chat::Usage,
    geometry::{NormBox, NormPoint},
};

#[derive(Debug, Clone, PartialEq)]
pub enum QuestionKind {
    /// Is the statement in `instructions` true?
    YesNo {
        when_true: Option<String>,
        when_false: Option<String>,
    },
    /// Pick one option. Each is a key and a description.
    Choice { options: Vec<(String, String)> },
    /// Rate on ordered levels, lowest first.
    Score { levels: Vec<String> },
    /// Find the element described by `instructions`.
    Locate,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// Key for the answer. Unique within a request.
    pub name: String,
    pub instructions: String,
    pub kind: QuestionKind,
}

#[derive(Debug, Clone)]
pub struct DecisionRequest {
    pub image: Arc<RgbImage>,
    /// Text context: goal, active step, last action.
    pub state: String,
    pub questions: Vec<Question>,
}

/// All probabilities and confidences run from 0 to 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Answer {
    YesNo {
        probability: f64,
    },
    Choice {
        choice: String,
        confidence: f64,
        probabilities: BTreeMap<String, f64>,
    },
    /// `score` is the expected level index, counted from 0.
    Score {
        score: f64,
        confidence: f64,
    },
    Locate {
        point: NormPoint,
        bbox: Option<NormBox>,
        confidence: f64,
    },
}

#[derive(Debug, Clone)]
pub struct DecisionResponse {
    /// One answer per question, keyed by question name.
    pub answers: BTreeMap<String, Answer>,
    pub usage: Usage,
    pub latency: Duration,
}

#[async_trait]
pub trait Decider: Send + Sync {
    fn name(&self) -> &str;
    /// Answers every question or fails. A missing answer is a [`ModelError::BadResponse`].
    async fn decide(&self, request: DecisionRequest) -> Result<DecisionResponse, ModelError>;
}
