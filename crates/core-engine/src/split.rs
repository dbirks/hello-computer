//! Planner/decider policy: the planner picks the actions, a fast decider
//! checks each follow-up on a fresh screenshot. A doubtful check takes a
//! matching plan alternative if there is one, and goes back to the planner
//! otherwise; anything still uncertain goes back to the planner too.

pub(crate) mod decide;
mod executor;
mod plan;
mod planner;
mod policy;
mod prefix;
pub(crate) mod questions;
mod schema;

pub use plan::SYSTEM_PROMPT;
pub use policy::SplitPolicy;

/// Alias with an explicit name for callers that host several policies.
pub const SPLIT_SYSTEM_PROMPT: &str = SYSTEM_PROMPT;

/// Thresholds for the follow-up gate. Every value is a probability or a
/// confidence from the decider, from 0 to 1.
///
/// The planner decides what to do; the decider only confirms that the screen
/// still matches the plan and points at the target. Any answer below a
/// threshold is doubt: the follow-ups are dropped and the planner looks
/// again. Valen supplies calibrated probabilities; other deciders supply
/// guesses, so the same thresholds apply to both.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitConfig {
    /// Minimum probability that a follow-up's expectation is visible.
    pub expect_threshold: f64,
    /// Maximum probability that something covers the follow-up's target.
    pub blocker_threshold: f64,
    /// Minimum confidence for a located target point.
    pub locate_threshold: f64,
    /// Minimum probability that a clicked control looks destructive.
    pub risk_threshold: f64,
    /// Minimum probability that an alternative's `when` is true before the
    /// alternative is carried out instead of the follow-up.
    pub alternative_threshold: f64,
}

impl Default for SplitConfig {
    fn default() -> Self {
        Self {
            expect_threshold: 0.70,
            blocker_threshold: 0.50,
            locate_threshold: 0.60,
            risk_threshold: 0.50,
            alternative_threshold: 0.70,
        }
    }
}
