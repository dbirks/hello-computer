//! Reuse saved steps for their own goal only, with a fast screen check
//! and planner fallback.

mod check;
mod executor;
mod pause;
pub mod picture;
mod policy;
pub mod recipe;

pub use picture::{Found, StepPicture};
pub use policy::ReplayPolicy;
pub use recipe::{Recipe, RecipeAction, RecipeError, RecipeStep};

/// Replay uses the direct planner prompt whenever it needs a live decision.
pub const REPLAY_SYSTEM_PROMPT: &str = crate::direct::SYSTEM_PROMPT;
