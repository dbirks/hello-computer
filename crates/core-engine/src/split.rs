//! Planner/decider policy with a small, inspectable waypoint plan.

mod action;
mod decide;
mod executor;
mod fallback;
mod plan;
mod planner;
mod policy;
mod schema;

pub use plan::SYSTEM_PROMPT;
pub use policy::SplitPolicy;

/// Alias with an explicit name for callers that host several policies.
pub const SPLIT_SYSTEM_PROMPT: &str = SYSTEM_PROMPT;

/// Thresholds used by the fast decider.
///
/// Valen supplies calibrated probabilities; ChatDecider supplies guesses.
/// A probability is not a confidence score, so low-confidence escalation uses
/// only the explicit choice/location confidence fields.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitConfig {
    /// Minimum probability that the active waypoint is already complete.
    pub done_threshold: f64,
    /// Minimum probability that a popup or other control blocks the target.
    pub blocker_threshold: f64,
    /// Minimum probability that the selected control looks destructive.
    pub risk_threshold: f64,
    /// Minimum confidence for choice and location answers. Lower values escalate.
    pub confidence_threshold: f64,
}

impl Default for SplitConfig {
    fn default() -> Self {
        Self {
            done_threshold: 0.80,
            blocker_threshold: 0.50,
            risk_threshold: 0.50,
            confidence_threshold: 0.60,
        }
    }
}
