//! Fake-model tests for the delegation policy.
// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

#[path = "delegate/cases.rs"]
mod cases;
mod common;
#[path = "delegate/flow.rs"]
mod flow;
#[path = "delegate/limits.rs"]
mod limits;
#[path = "delegate/review.rs"]
mod review;
#[path = "delegate/review_actions.rs"]
mod review_actions;
#[path = "delegate/safety.rs"]
mod safety;
#[path = "delegate/support.rs"]
mod support;
