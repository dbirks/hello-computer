// The replay executor must not throw the decider's errors away: every
// place that hands the turn to the planner after a decider failure logs a
// warning. These tests capture the log with a small subscriber, because
// the core-engine dev-dependencies do not include a tracing backend.
// Test assertions use unwrap to stay readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::{
    fmt,
    sync::{Arc, Mutex},
};

use agent_types::{DecisionResponse, TraceEvent, Usage};
use common::*;
use core_engine::{Ledger, Policy, ReplayPolicy, Step};
use replay_support::*;

/// Collects every event field into strings, so a test can ask whether a
/// warning was logged.
#[derive(Clone, Default)]
struct WarnLog(Arc<Mutex<Vec<String>>>);

impl WarnLog {
    fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl tracing::Subscriber for WarnLog {
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::always()
    }

    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::WARN
    }

    // A replay run never opens a span; the stubs keep the compiler quiet.
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct Collect(Arc<Mutex<Vec<String>>>);
        impl tracing::field::Visit for Collect {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
                if field.name() == "message" {
                    self.0.lock().unwrap().push(format!("{value:?}"));
                }
            }
        }
        event.record(&mut Collect(Arc::clone(&self.0)));
    }
}

fn escalations(recorder: &FakeRecorder) -> Vec<String> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Escalation { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect()
}

fn one_click_policy(decider: Arc<ScriptedDecider>) -> ReplayPolicy {
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    ReplayPolicy::new(
        planner,
        decider,
        Some(recipe("same", vec![recipe_step("One", false)])),
    )
}

#[tokio::test]
async fn a_decider_error_is_logged() {
    // An empty decider answers every call with an error.
    let mut policy = one_click_policy(ScriptedDecider::new(Vec::new()));
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    // The subscriber is thread-local; the current-thread test runtime keeps
    // the whole run on this thread.
    let log = WarnLog::default();
    let dispatch = tracing::Dispatch::new(Arc::new(log.clone()));
    let _guard = tracing::dispatcher::set_default(&dispatch);
    let ctx = context("same", &ledger, &frame, 0, None);
    let step = policy.next_step(ctx, &recorder).await.unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(escalations(&recorder), vec!["decider_error".to_string()]);
    assert!(
        log.lines().iter().any(|line| line.contains("failed")),
        "the decider error must be logged: {:?}",
        log.lines()
    );
}

#[tokio::test]
async fn a_bad_decider_answer_is_logged() {
    // The decider answers, but the answer has no visible answer at all,
    // so the check cannot read it.
    let empty = DecisionResponse {
        answers: Default::default(),
        usage: Usage::default(),
        latency: Default::default(),
    };
    let mut policy = one_click_policy(ScriptedDecider::new(vec![empty]));
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let log = WarnLog::default();
    let dispatch = tracing::Dispatch::new(Arc::new(log.clone()));
    let _guard = tracing::dispatcher::set_default(&dispatch);
    let ctx = context("same", &ledger, &frame, 0, None);
    let step = policy.next_step(ctx, &recorder).await.unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(escalations(&recorder), vec!["decider_error".to_string()]);
    assert!(
        log.lines().iter().any(|line| line.contains("read")),
        "the bad answer must be logged: {:?}",
        log.lines()
    );
}

#[tokio::test]
async fn a_look_ahead_error_is_logged() {
    // The current step is not visible, the next one is out of reach, and
    // the second question set fails: the look-ahead error must be logged
    // even though the run goes on with the planner.
    let planner = Arc::new(FakeChatModel::from_json(vec![direct_answer("done", "")]));
    let decider = ScriptedDecider::new(vec![decision_with_next(
        0.0,
        0.0,
        1.0,
        Some((0.4, 0.0, 1.0)),
    )]);
    let mut policy = ReplayPolicy::new(
        planner,
        decider.clone(),
        Some(recipe(
            "same",
            vec![
                recipe_step("One", false),
                recipe_step("Two", false),
                recipe_step("Three", false),
            ],
        )),
    )
    .with_look_ahead(true);
    let frame = frame(0);
    let ledger = Ledger::new();
    let recorder = FakeRecorder::default();
    let log = WarnLog::default();
    let dispatch = tracing::Dispatch::new(Arc::new(log.clone()));
    let _guard = tracing::dispatcher::set_default(&dispatch);
    let ctx = context("same", &ledger, &frame, 0, None);
    let step = policy.next_step(ctx, &recorder).await.unwrap();
    assert!(matches!(step, Step::Done { .. }));
    assert_eq!(escalations(&recorder), vec!["decider_error".to_string()]);
    assert!(
        log.lines().iter().any(|line| line.contains("look-ahead")),
        "the look-ahead error must be logged: {:?}",
        log.lines()
    );
}
