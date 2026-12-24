//! Reuse saved steps, with a fast screen check and planner fallback.

mod check;
mod early;
mod executor;
mod fast_fit;
mod fit;
mod look_ahead;
mod planner_match;
mod policy;
pub mod recipe;

pub use policy::ReplayPolicy;
pub use recipe::{Recipe, RecipeAction, RecipeError, RecipeStep};

/// Replay uses the direct planner prompt whenever it needs a live decision.
pub const REPLAY_SYSTEM_PROMPT: &str = crate::direct::SYSTEM_PROMPT;
