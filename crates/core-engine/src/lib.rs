//! See docs/ARCHITECTURE.md.

/// The policy that queues steps for one screen and announces the end; see
/// the module for the rules.
pub mod ahead;
mod aim;
pub mod check_done;
/// The repeat memory of `DirectPolicy`; see the module for the rules.
pub(crate) mod circles;
pub mod delegate;
pub mod direct;
pub mod engine;
pub mod growing;
pub mod ledger;
pub mod loops;
pub mod policy;
pub mod recipe_hint;
pub mod recipient;
pub mod replay;
pub mod safety;
pub mod screen_diff;
/// The rules of the senior turns; the growing policy calls them.
pub(crate) mod senior;
pub mod split;

pub use ahead::{AheadConfig, AheadPolicy};
pub use aim::is_aim_reason;
pub use delegate::{DelegateConfig, DelegatePolicy};
pub use direct::DirectPolicy;
pub use engine::{Engine, EngineConfig};
pub use growing::GrowingPolicy;
pub use ledger::Ledger;
pub use loops::{LoopsConfig, LoopsPolicy};
pub use policy::{LastAction, Policy, Step, StepContext};
pub use replay::ReplayPolicy;
pub use split::{SplitConfig, SplitPolicy};
