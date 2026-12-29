// Test fixtures use unwrap to keep assertions readable.
#![allow(clippy::unwrap_used)]

mod common;
mod replay_support;

use std::sync::Arc;

use agent_types::{ModelError, Recorder, SessionStatus, TraceEvent};
use common::{FakeBackend, FakeChatModel, FakeRecorder, click, done};
use core_engine::{
    DirectPolicy, Engine, EngineConfig, Policy, ReplayPolicy, Step, StepContext, replay::Recipe,
};
use replay_support::{ScriptedDecider, direct_answer, recipe, recipe_step, stop};
use tokio::sync::{broadcast, mpsc};

fn config(max_ticks: u32) -> EngineConfig {
    EngineConfig {
        max_ticks,
        max_run_secs: 30,
        settle_ms: 0,
        look_again: false,
        check_recipient: false,
        no_progress_limit: 100,
        ..Default::default()
    }
}

fn wait_step() -> Step {
    Step::Act {
        action: agent_types::Action::Wait { ms: 0 },
        target: "planner wait".into(),
        note: None,
        risk: false,
        why_risky: String::new(),
    }
}

async fn run_engine(
    policy: Box<dyn Policy>,
    max_ticks: u32,
) -> (SessionStatus, Arc<FakeBackend>, Arc<FakeRecorder>) {
    let backend = Arc::new(FakeBackend::new(0));
    backend.set_change_on_action(false);
    let recorder = Arc::new(FakeRecorder::default());
    let (command_tx, mut command_rx) = mpsc::channel(4);
    let (event_tx, _event_rx) = broadcast::channel(32);
    let mut engine = Engine::new(backend.clone(), policy, recorder.clone(), config(max_ticks));
    let status = engine.run("same", &mut command_rx, &event_tx).await;
    drop(command_tx);
    (status, backend, recorder)
}

fn action_ticks(recorder: &FakeRecorder) -> Vec<u32> {
    recorder
        .events()
        .iter()
        .filter_map(|event| match event {
            TraceEvent::ActionExec { tick, .. } => Some(*tick),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn one_replay_second_look_gets_one_more_step() {
    let planner = Arc::new(FakeChatModel::from_json(vec![
        direct_answer("click", "Recipe button"),
        direct_answer("done", ""),
    ]));
    let decider = ScriptedDecider::new(vec![stop(), stop()]);
    let policy = ReplayPolicy::new(
        decider,
        Some(recipe("same", vec![recipe_step("Recipe button", false)])),
        Box::new(DirectPolicy::new(planner)),
    );
    let (status, _backend, recorder) = run_engine(Box::new(policy), 2).await;
    assert!(matches!(status, SessionStatus::Done { .. }));
    // The wait keeps tick 0; the planner click is tick 1, and the final
    // decision at tick 2 is allowed because the wait was free.
    assert_eq!(action_ticks(&recorder), vec![0, 1]);
}

#[tokio::test]
async fn a_planner_wait_still_consumes_a_step() {
    let planner = common::ScriptedPolicy::new(vec![Ok(wait_step()), Ok(click("paid")), Ok(done())]);
    let policy = ReplayPolicy::new(
        ScriptedDecider::new(Vec::new()),
        Some(Recipe {
            goal: "same".into(),
            steps: Vec::new(),
        }),
        Box::new(planner),
    );
    let (status, _backend, recorder) = run_engine(Box::new(policy), 2).await;
    assert!(matches!(status, SessionStatus::Failed { .. }));
    assert_eq!(action_ticks(&recorder), vec![0, 1]);
}

/// A policy with free waits isolates the engine's half-limit cap from the
/// replay state machine. The waits have no real duration.
struct FreePolicy(common::ScriptedPolicy);

#[async_trait::async_trait]
impl Policy for FreePolicy {
    fn name(&self) -> &str {
        "free-test"
    }

    fn system_prompt(&self) -> &str {
        "test policy"
    }

    async fn next_step(
        &mut self,
        ctx: StepContext<'_>,
        recorder: &dyn Recorder,
    ) -> Result<Step, ModelError> {
        self.0.next_step(ctx, recorder).await
    }

    async fn summarize(&mut self, lines: &[String]) -> Result<String, ModelError> {
        self.0.summarize(lines).await
    }

    fn last_step_is_free(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn free_steps_are_capped_at_half_the_tick_limit() {
    let planner = common::ScriptedPolicy::new(vec![
        Ok(wait_step()),
        Ok(wait_step()),
        Ok(click("paid")),
        Ok(done()),
    ]);
    let (status, _backend, recorder) = run_engine(Box::new(FreePolicy(planner)), 2).await;
    assert!(matches!(status, SessionStatus::Failed { .. }));
    // Only the first wait is free. The second wait and the paid click use
    // the remaining budget, so the final done is not reached.
    assert_eq!(action_ticks(&recorder), vec![0, 1, 2]);
}
