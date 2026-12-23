// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use model_clients::probe::ProbeResult;

use super::*;

/// A checker that answers from a fixed list of outcomes, repeating the last
/// one once the list runs out, and counts how often it was called.
#[derive(Debug)]
struct FakeChecker {
    outcomes: Arc<Vec<bool>>,
    calls: AtomicUsize,
}

impl FakeChecker {
    fn new(outcomes: Vec<bool>) -> Arc<Self> {
        Arc::new(Self {
            outcomes: Arc::new(outcomes),
            calls: AtomicUsize::new(0),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl HealthChecker for FakeChecker {
    fn check(&self) -> Pin<Box<dyn Future<Output = HealthOutcome> + Send + '_>> {
        Box::pin(async move {
            let index = self.calls.fetch_add(1, Ordering::SeqCst);
            let healthy = self
                .outcomes
                .get(index)
                .copied()
                .unwrap_or_else(|| *self.outcomes.last().unwrap());
            HealthOutcome {
                healthy,
                detail: if healthy {
                    "ok".into()
                } else {
                    "the model did not answer".into()
                },
            }
        })
    }
}

fn gate(trigger: usize, max_waits: u32) -> HealthGate {
    // Tests must not really sleep for a minute per wait.
    HealthGate {
        trigger,
        wait: Duration::ZERO,
        max_waits,
    }
}

/// Builds a breaker over the fake checker; the checker handle stays concrete
/// so the test can count calls on it.
fn breaker(gate: HealthGate, checker: &Arc<FakeChecker>) -> InfraBreaker {
    // The value coerces to the trait object at this annotation; the concrete
    // handle stays available so the test can count calls on it.
    let dyn_checker: Arc<dyn HealthChecker> = checker.clone();
    InfraBreaker::new(gate, dyn_checker)
}

#[test]
fn the_default_gate_matches_the_documented_numbers() {
    let gate = HealthGate::default();
    assert_eq!(gate.trigger, 3);
    assert_eq!(gate.wait, Duration::from_secs(60));
    assert_eq!(gate.max_waits, 10);
}

#[tokio::test]
async fn the_breaker_waits_only_after_the_trigger_is_reached() {
    let checker = FakeChecker::new(vec![true]);
    let mut breaker = breaker(gate(3, 10), &checker);
    breaker.after_unit(true).await.unwrap();
    breaker.after_unit(true).await.unwrap();
    assert_eq!(checker.calls(), 0, "two failures must not check yet");
    breaker.after_unit(true).await.unwrap();
    assert_eq!(checker.calls(), 1, "the third failure must check");
    // A passing unit resets the streak.
    breaker.after_unit(false).await.unwrap();
    breaker.after_unit(true).await.unwrap();
    breaker.after_unit(true).await.unwrap();
    assert_eq!(checker.calls(), 1);
}

#[tokio::test]
async fn the_breaker_gives_up_after_the_maximum_waits() {
    let checker = FakeChecker::new(vec![false]);
    let mut breaker = breaker(gate(2, 3), &checker);
    breaker.after_unit(true).await.unwrap();
    let error = breaker.after_unit(true).await.unwrap_err().to_string();
    assert!(error.contains("giving up"), "{error}");
    assert_eq!(checker.calls(), 3);
    assert_eq!(breaker.waits(), 3);
}

#[tokio::test]
async fn the_breaker_goes_on_when_a_wait_checks_healthy() {
    let checker = FakeChecker::new(vec![false, true]);
    let mut breaker = breaker(gate(3, 10), &checker);
    breaker.after_unit(true).await.unwrap();
    breaker.after_unit(true).await.unwrap();
    // The third failure triggers the checks: the first fails, the second
    // passes, and the run goes on.
    breaker.after_unit(true).await.unwrap();
    assert_eq!(checker.calls(), 2);
    // The streak and the wait count start fresh: two more failures do not
    // check again before the trigger.
    breaker.after_unit(false).await.unwrap();
    breaker.after_unit(true).await.unwrap();
    breaker.after_unit(true).await.unwrap();
    assert_eq!(checker.calls(), 2);
    // A third failure checks again; the outcome repeats the last one, so the
    // breaker goes on without new waits.
    breaker.after_unit(true).await.unwrap();
    assert_eq!(checker.calls(), 3);
    assert_eq!(breaker.waits(), 0);
}

#[test]
fn only_the_rows_that_matter_are_judged() {
    let row = |name: &str, ok: bool| ProbeResult {
        name: name.into(),
        ok,
        detail: String::new(),
        latency: Duration::ZERO,
    };
    let results = vec![
        row("planner: screenshot + JSON", true),
        row("decider: chat answer", false),
        row("voice: session handshake", false),
    ];
    // A direct run judges the planner only; a failed decider is ignored.
    let judged = relevant_rows(&results, false);
    assert_eq!(judged.len(), 1);
    assert!(judged[0].name.starts_with("planner"));
    // A split run also judges the decider rows.
    let judged = relevant_rows(&results, true);
    assert_eq!(judged.len(), 2);
    // Voice never gates a run, healthy or not.
    assert!(!judged.iter().any(|result| result.name.starts_with("voice")));
}

#[test]
fn only_failed_decider_rows_stop_a_split_run() {
    let row = |name: &str, ok: bool| ProbeResult {
        name: name.into(),
        ok,
        detail: "the model did not answer".into(),
        latency: Duration::ZERO,
    };
    // A healthy probe has no failures, whatever the other rows say.
    let healthy = vec![
        row("planner: screenshot + JSON", true),
        row("decider: chat answer", true),
    ];
    assert!(decider_failures(&healthy).is_empty());
    // A planner failure alone does not stop a split run on the decider gate.
    let planner_down = vec![
        row("planner: screenshot + JSON", false),
        row("decider: chat answer", true),
    ];
    assert!(decider_failures(&planner_down).is_empty());
    // A failed chat or valen row does, and the message names the row.
    let decider_down = vec![
        row("planner: screenshot + JSON", true),
        row("decider: chat answer", false),
    ];
    let failures = decider_failures(&decider_down);
    assert_eq!(failures.len(), 1);
    assert!(
        failures[0].contains("decider: chat answer"),
        "{}",
        failures[0]
    );
    let valen_down = vec![row("valen: yes/no probability", false)];
    assert_eq!(decider_failures(&valen_down).len(), 1);
}
