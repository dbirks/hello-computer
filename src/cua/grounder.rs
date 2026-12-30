use crate::capture::CapturedFrame;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GrounderError {
    #[error("grounder is disabled")]
    Disabled,
    #[error("grounder request failed: {0}")]
    Request(String),
    #[error("failed to parse grounder coordinates: {0}")]
    Parse(String),
    #[error("image processing failed: {0}")]
    Image(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroundedPoint {
    pub x: i32,
    pub y: i32,
}

#[async_trait::async_trait]
pub trait Grounder: Send + Sync {
    async fn locate(
        &self,
        frame: &CapturedFrame,
        target: &str,
    ) -> Result<Option<GroundedPoint>, GrounderError>;
}
