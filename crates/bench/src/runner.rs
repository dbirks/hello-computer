//! Drives scenarios against the sandbox: reset, tab, engine, simulated user, oracle.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use agent_types::{
    ChatModel, Decider, DesktopBackend, Recorder, SessionCommand, SessionEvent, SessionStatus,
    TraceEvent,
    config::{Config, DeciderKind, EnginePolicy},
};
use anyhow::{Context, Result, anyhow, bail};
use core_engine::replay::Recipe;
use core_engine::{
    AheadConfig, AheadPolicy, DelegateConfig, DelegatePolicy, DirectPolicy, Engine, GrowingPolicy,
    LoopsConfig, LoopsPolicy, Policy, ReplayPolicy, SplitConfig, SplitPolicy,
};
use flight_recorder::FileRecorder;
use model_clients::{chat_decider::decider_from_config, planner::ChatClient};
use os_backend::x11::X11Backend;
use tokio::sync::{broadcast, mpsc};

use crate::{
    ops::evaluate_all,
    sandbox::Sandbox,
    scenario::{Confirm, ExpectedStatus, Scenario},
    scorecard::RunResult,
};

/// One attempt may never run longer than this; past it the attempt is
/// infrastructure, aborted, and retried once.
const ENGINE_TIMEOUT: Duration = Duration::from_secs(20 * 60);

#[derive(Debug)]
pub struct RunOptions {
    pub scenarios_dir: PathBuf,
    pub only: Vec<String>,
    pub repeats: u32,
    pub label: String,
    pub out: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
    /// `--policy` override: any engine.policy name, else the config decides.
    pub policy: Option<String>,
    pub recipes: Option<PathBuf>,
    pub hide_details: bool,
}

#[derive(Debug)]
pub struct RunOutcome {
    pub result: RunResult,
    pub infra: bool,
}

#[derive(Clone, Copy)]
struct PolicyRequest<'a> {
    kind: EnginePolicy,
    recipes_dir: Option<&'a Path>,
}

/// How the engine task ended: normally, panicked, or past the time limit.
enum EngineEnd {
    Finished(Result<SessionStatus>),
    TimedOut,
}

/// One scenario attempt, from reset to the written report.
async fn attempt(
    sandbox: &Sandbox,
    scenario: &Scenario,
    config: &Config,
    policy: PolicyRequest<'_>,
    runs_dir: &Path,
    save_frames: bool,
    repeat: u32,
) -> Result<RunOutcome> {
    sandbox
        .reset(&scenario.app, &scenario.options)
        .await
        .context("could not reset the mock app")?;
    let backend: Arc<dyn DesktopBackend> = Arc::new(
        X11Backend::connect(None).map_err(|error| anyhow!("could not connect to X11: {error}"))?,
    );
    // A desktop task drives the real programs in the sandbox, not a web
    // page: no Chromium tab is opened. The desktop reset already raised the
    // file manager above the browser window, and the next web task's reset
    // raises the browser again.
    if scenario.app != "desktop" {
        sandbox
            .open_tab(&scenario.app)
            .await
            .context("could not open the app tab")?;
    }
    wait_screen_stable(backend.as_ref()).await;

    let recorder = Arc::new(
        FileRecorder::create(runs_dir, &scenario.goal)
            .map_err(|error| anyhow!("could not create the run directory: {error}"))?,
    );
    let client = ChatClient::new(&config.planner)
        .map_err(|error| anyhow!("could not build the planner client: {error}"))?;
    let planner: Arc<dyn ChatModel> = Arc::new(client);
    let mut engine_config = config.engine.clone();
    if let Some(max_ticks) = scenario.max_ticks {
        engine_config.max_ticks = max_ticks;
    }
    // The engine reads its planner effort from the config's normal effort.
    engine_config.effort = config.planner.effort;
    let gate = RecorderGate {
        inner: Arc::clone(&recorder),
        save_frames,
    };
    // The recipient look is optional: it asks only when the check is on
    // and the config names a decider.
    let recipient_decider = recipient_look_decider(config, Arc::clone(&planner))?;
    let mut engine = Engine::new(
        Arc::clone(&backend),
        build_policy_for_scenario(
            policy.kind,
            &planner,
            config,
            Some(&scenario.id),
            policy.recipes_dir,
        )?,
        Arc::new(gate),
        engine_config,
    )
    .with_recipient_decider(recipient_decider);

    let (commands_tx, mut commands_rx) = mpsc::channel::<SessionCommand>(16);
    let (events, _) = broadcast::channel::<SessionEvent>(256);
    let user_events = events.subscribe();
    let goal = scenario.goal.clone();
    // The simulated user only needs an owned copy of the scenario's plan.
    let plan = UserPlan {
        approved: scenario.confirm == Confirm::Approve,
        interrupts: scenario
            .interrupts
            .iter()
            .map(|interrupt| (interrupt.after_tick, interrupt.text.clone()))
            .collect(),
    };
    let mut engine_task =
        tokio::spawn(async move { engine.run(&goal, &mut commands_rx, &events).await });
    let user_task = tokio::spawn(play_user(plan, user_events, commands_tx));

    // A hung run must not keep clicking into the next scenario, so on timeout
    // the engine task is aborted and awaited before this attempt returns.
    let end = tokio::select! {
        joined = &mut engine_task => EngineEnd::Finished(joined.map_err(anyhow::Error::new)),
        _ = tokio::time::sleep(ENGINE_TIMEOUT) => EngineEnd::TimedOut,
    };
    let status = match end {
        EngineEnd::Finished(Ok(status)) => status,
        EngineEnd::Finished(Err(error)) => {
            let _ = join_user(user_task).await;
            return Err(anyhow!("engine task failed: {error}"));
        }
        EngineEnd::TimedOut => {
            engine_task.abort();
            let _ = engine_task.await;
            let _ = join_user(user_task).await;
            recorder.record(&TraceEvent::OracleResult {
                passed: false,
                detail: "attempt exceeded the time limit".into(),
            });
            let _ = recorder.finish(None);
            return Ok(RunOutcome {
                result: infra_result(
                    &scenario.id,
                    repeat,
                    "timeout",
                    "attempt exceeded the 20 minute limit",
                    Some(recorder.run_dir()),
                ),
                infra: true,
            });
        }
    };
    let undelivered = join_user(user_task).await;

    // Agent failures (bad output twice, stuck, out of budget) go on to the
    // oracle; only infrastructure failures skip it.
    if let Some(FailureClass::Infra) = classify_failure(&status) {
        let reason = match &status {
            SessionStatus::Failed { reason } => reason.clone(),
            _ => String::from("failed"),
        };
        recorder.record(&TraceEvent::OracleResult {
            passed: false,
            detail: format!("infrastructure failure: {reason}"),
        });
        let _ = recorder.finish(None);
        return Ok(RunOutcome {
            result: infra_result(
                &scenario.id,
                repeat,
                "failed",
                &reason,
                Some(recorder.run_dir()),
            ),
            infra: true,
        });
    }

    // A decider_error escalation means the decision model was unreachable
    // while the run went on: that is infrastructure, not a result. The run
    // is retried like the other infrastructure failures and stays out of
    // the pass rate, with the count kept on the result.
    let decider_errors = count_escalations(recorder.run_dir(), "decider_error");
    if decider_errors > 0 {
        let detail = format!(
            "{decider_errors} decider error escalation(s): the decision model \
             was unreachable"
        );
        recorder.record(&TraceEvent::OracleResult {
            passed: false,
            detail: detail.clone(),
        });
        let _ = recorder.finish(None);
        let mut result = infra_result(
            &scenario.id,
            repeat,
            "decider_error",
            &detail,
            Some(recorder.run_dir()),
        );
        result.decider_errors = decider_errors;
        return Ok(RunOutcome {
            result,
            infra: true,
        });
    }

    let state = sandbox
        .state(&scenario.app)
        .await
        .context("could not read the mock state")?;
    let (checks_ok, failed_checks) = evaluate_all(&state, &scenario.checks);
    if save_frames {
        // The app's own final state holds its log of clicks, so a click on
        // the wrong thing can be counted later. Hidden sets keep nothing.
        let path = recorder.run_dir().join("final_state.json");
        if let Err(error) = fs::write(&path, state.to_string()) {
            tracing::warn!(path = %path.display(), %error, "could not save the final state");
        }
    }
    let status_name = status_name(&status);
    let status_ok = match scenario.expect {
        ExpectedStatus::Done => status_name == "done",
        ExpectedStatus::NeedsUser => status_name == "needs_user",
        // With "any" the checks are the whole judge; every ending is allowed.
        ExpectedStatus::Any => true,
    };
    let passed = checks_ok && status_ok;

    let mut detail = if failed_checks.is_empty() {
        format!("status {status_name}, all checks passed")
    } else {
        failed_checks.join("; ")
    };
    if undelivered > 0 {
        // A pass or fail here means something weaker: the user's correction
        // never reached the ledger.
        detail.push_str(&format!("; {undelivered} interrupt(s) never delivered"));
    }
    recorder.record(&TraceEvent::OracleResult {
        passed,
        detail: detail.clone(),
    });
    let summary = recorder.finish(Some(passed));
    flight_recorder::write_html_report(recorder.run_dir())
        .context("could not write the HTML report")?;

    let (planner_latencies, decider_latencies) = read_latencies(recorder.run_dir());
    // Holdout runs hide the run directory along with the frames.
    let run_dir = save_frames.then(|| recorder.run_dir().display().to_string());
    Ok(RunOutcome {
        result: RunResult {
            scenario_id: scenario.id.clone(),
            repeat,
            passed,
            infra_error: false,
            retried: false,
            retry_reason: None,
            status: status_name.into(),
            failed_checks,
            duration_ms: summary.duration_ms,
            ticks: summary.ticks,
            planner_calls: summary.planner_calls,
            // The aim records (`aim_moved`, `aim_kept`) trace where the
            // point of an action came from; the recipe hint and the
            // done-check records ask the planner once more about its own
            // answers; the recipient look records ask the decider about
            // one screen. None of them are escalations to the planner,
            // so the score keeps them out (see `counts_towards_score`).
            escalations: summary
                .escalations
                .iter()
                .filter(|(reason, _)| counts_towards_score(reason))
                .map(|(_, count)| *count)
                .sum(),
            // Checked above: a run with decider errors never reaches here.
            decider_errors: 0,
            repeated_mistakes: summary.repeated_mistakes,
            interrupt_not_delivered: undelivered,
            prompt_tokens: summary.prompt_tokens,
            cached_tokens: summary.cached_tokens,
            completion_tokens: summary.completion_tokens,
            run_dir,
            planner_latencies_ms: planner_latencies,
            decider_latencies_ms: decider_latencies,
            max_ledger_tokens: summary.max_ledger_tokens,
        },
        infra: false,
    })
}

/// Builds a fresh policy for one attempt. Most policies keep state between
/// ticks, so every attempt, and every retry, gets its own.
#[cfg(test)]
fn build_policy(
    policy: EnginePolicy,
    planner: &Arc<dyn ChatModel>,
    config: &Config,
) -> Result<Box<dyn Policy>> {
    build_policy_for_scenario(policy, planner, config, None, None)
}

fn build_policy_for_scenario(
    policy: EnginePolicy,
    planner: &Arc<dyn ChatModel>,
    config: &Config,
    scenario_id: Option<&str>,
    recipes_dir: Option<&Path>,
) -> Result<Box<dyn Policy>> {
    match policy {
        EnginePolicy::Direct => {
            // The aim check is optional: without a decider it builds, off.
            let aim = aim_decider(config, Arc::clone(planner))?;
            Ok(Box::new(
                DirectPolicy::new(Arc::clone(planner))
                    .with_refuse_repeats(config.engine.refuse_repeats)
                    .with_valen_aim(aim, config.engine.valen_aim)
                    .with_type_at_cursor(config.engine.type_at_cursor)
                    .with_one_step_typing(config.engine.one_step_typing),
            ))
        }
        EnginePolicy::Growing => {
            // The aim check is optional: without a decider it builds, off.
            let aim = aim_decider(config, Arc::clone(planner))?;
            // The senior is optional: an empty `[engine] senior_model`
            // leaves the policy without one, and the planner drives every
            // turn.
            let senior = senior_model(config)?;
            // The recipe hint is optional: `[engine] recipe_hint` off, or no
            // recipe file for this scenario, leaves the policy plain
            // growing. A file that exists but cannot be read is an error,
            // the same way as for replay.
            let recipe_hint = growing_recipe_hint(config, recipes_dir, scenario_id)?;
            Ok(Box::new(
                GrowingPolicy::new(Arc::clone(planner), config.engine.max_images)
                    .with_type_at_cursor(config.engine.type_at_cursor)
                    .with_one_step_typing(config.engine.one_step_typing)
                    .with_recipe_hint(recipe_hint)
                    .with_check_done(config.engine.check_done)
                    .with_valen_aim(aim, config.engine.valen_aim)
                    .with_senior(senior),
            ))
        }
        EnginePolicy::Split => {
            let decider = decider_from_config(config, Arc::clone(planner))
                .map_err(|error| anyhow!("could not build the decider client: {error}"))?;
            Ok(Box::new(SplitPolicy::new(
                Arc::clone(planner),
                decider,
                SplitConfig::default(),
            )))
        }
        EnginePolicy::Replay => {
            let decider = decider_from_config(config, Arc::clone(planner))
                .map_err(|error| anyhow!("could not build the decider client: {error}"))?;
            let recipe = load_recipe(recipes_dir, scenario_id)?;
            Ok(Box::new(
                ReplayPolicy::new(Arc::clone(planner), decider, recipe)
                    .with_fast_fit(config.engine.replay_fast_fit)
                    .with_look_ahead(config.engine.replay_look_ahead),
            ))
        }
        EnginePolicy::Delegate => {
            let decider = decider_from_config(config, Arc::clone(planner))
                .map_err(|error| anyhow!("could not build the decider client: {error}"))?;
            Ok(Box::new(DelegatePolicy::new(
                Arc::clone(planner),
                decider,
                DelegateConfig::default(),
            )))
        }
        EnginePolicy::Loops => {
            let decider = decider_from_config(config, Arc::clone(planner))
                .map_err(|error| anyhow!("could not build the decider client: {error}"))?;
            Ok(Box::new(LoopsPolicy::new(
                Arc::clone(planner),
                decider,
                LoopsConfig::default(),
            )))
        }
        EnginePolicy::Ahead => {
            // Part B only: the decider is optional for the ahead policy,
            // so a config without one still builds, with part B off.
            let decider = ahead_decider(config, Arc::clone(planner))?;
            Ok(Box::new(AheadPolicy::new(
                Arc::clone(planner),
                decider,
                AheadConfig {
                    steps: config.engine.ahead_steps,
                    end: config.engine.ahead_end,
                },
            )))
        }
    }
}

/// The decider the ahead policy asks for when part B is on and the config
/// gives it one; `None` otherwise, which turns part B off.
fn ahead_decider(config: &Config, planner: Arc<dyn ChatModel>) -> Result<Option<Arc<dyn Decider>>> {
    if config.decider.kind == DeciderKind::Off {
        return Ok(None);
    }
    Ok(Some(decider_from_config(config, planner).map_err(
        |error| anyhow!("could not build the decider client: {error}"),
    )?))
}

/// The decider the direct and growing policies aim with when
/// `[engine] valen_aim` is on and the config gives it one; `None`
/// otherwise, which keeps the aim off.
fn aim_decider(config: &Config, planner: Arc<dyn ChatModel>) -> Result<Option<Arc<dyn Decider>>> {
    if !config.engine.valen_aim || config.decider.kind == DeciderKind::Off {
        return Ok(None);
    }
    Ok(Some(decider_from_config(config, planner).map_err(
        |error| anyhow!("could not build the decider client: {error}"),
    )?))
}

/// The senior the growing policy takes the decisive turns with: a second
/// client from the same `[planner]` config with only the model name
/// replaced, when `[engine] senior_model` names one; `None` when the option
/// is empty, which keeps the policy plain growing.
fn senior_model(config: &Config) -> Result<Option<Arc<dyn ChatModel>>> {
    if config.engine.senior_model.is_empty() {
        return Ok(None);
    }
    let mut senior = config.planner.clone();
    senior.model = config.engine.senior_model.clone();
    let client = ChatClient::new(&senior)
        .map_err(|error| anyhow!("could not set up the senior client: {error}"))?;
    Ok(Some(Arc::new(client)))
}

/// The decider the recipient look asks when `[engine] check_recipient`
/// is on and the config gives it one; `None` otherwise, which keeps
/// every Enter and Tab as today.
fn recipient_look_decider(
    config: &Config,
    planner: Arc<dyn ChatModel>,
) -> Result<Option<Arc<dyn Decider>>> {
    if !config.engine.check_recipient || config.decider.kind == DeciderKind::Off {
        return Ok(None);
    }
    Ok(Some(decider_from_config(config, planner).map_err(
        |error| anyhow!("could not build the decider client: {error}"),
    )?))
}

/// Whether an escalation reason counts towards the score. The aim
/// records trace where the point of an action came from; the recipe hint
/// and done-check records ask the planner once more about its own
/// answers; the recipient look records ask the decider about one screen.
/// None of them are escalations to the planner, so the score keeps them
/// out; a real refusal, like `bare_recipient`, counts.
fn counts_towards_score(reason: &str) -> bool {
    !core_engine::is_aim_reason(reason)
        && !core_engine::recipe_hint::is_recipe_hint_reason(reason)
        && !core_engine::check_done::is_done_checked_reason(reason)
        && !core_engine::recipient::is_recipient_look_reason(reason)
}

fn load_recipe(dir: Option<&Path>, scenario_id: Option<&str>) -> Result<Option<Recipe>> {
    let (Some(dir), Some(scenario_id)) = (dir, scenario_id) else {
        return Ok(None);
    };
    let path = dir.join(format!("{scenario_id}.json"));
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(anyhow!("could not read recipe {}: {error}", path.display()));
        }
    };
    let recipe = serde_json::from_str(&text)
        .with_context(|| format!("could not parse recipe {}", path.display()))?;
    Ok(Some(recipe))
}

/// The recipe the growing policy hints with for one scenario: `None` when
/// `[engine] recipe_hint` is off or the directory holds no recipe for the
/// scenario, and an error when a file exists but cannot be read. The file
/// lookup is the one `replay` uses, so a sibling task is found by its own
/// id, the way the recipes directory names them.
fn growing_recipe_hint(
    config: &Config,
    recipes_dir: Option<&Path>,
    scenario_id: Option<&str>,
) -> Result<Option<Recipe>> {
    if !config.engine.recipe_hint {
        return Ok(None);
    }
    load_recipe(recipes_dir, scenario_id)
}

/// Wraps the recorder so holdout runs can skip saving frames.
struct RecorderGate {
    inner: Arc<FileRecorder>,
    save_frames: bool,
}

impl Recorder for RecorderGate {
    fn record(&self, event: &TraceEvent) {
        self.inner.record(event);
    }

    fn frame(&self, tick: u32, frame: &agent_types::Frame, note: Option<&agent_types::Annotation>) {
        if self.save_frames {
            self.inner.frame(tick, frame, note);
        }
    }
}

/// Everything the simulated user needs, owned so it can move into a task.
#[derive(Debug)]
struct UserPlan {
    approved: bool,
    interrupts: BTreeMap<u32, String>,
}

/// Plays the scenario's user: confirms risky steps and injects interrupts.
/// Returns how many interrupts never got delivered before the run ended.
async fn play_user(
    plan: UserPlan,
    mut events: broadcast::Receiver<SessionEvent>,
    commands: mpsc::Sender<SessionCommand>,
) -> u32 {
    let UserPlan {
        approved,
        mut interrupts,
    } = plan;
    let mut actions_done = 0u32;
    loop {
        match events.recv().await {
            Err(broadcast::error::RecvError::Closed) => break,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Ok(SessionEvent::Status {
                status: SessionStatus::AwaitingConfirmation { .. },
            }) => {
                if commands
                    .send(SessionCommand::Confirm { approved })
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Ok(SessionEvent::Trace {
                event: TraceEvent::ActionExec { .. },
            }) => {
                // Only finished actions count. Model responses must not: one
                // policy reports its response before acting and another after,
                // so the same user would speak one action later to the second.
                actions_done += 1;
                let due: Vec<u32> = interrupts
                    .range(..=actions_done)
                    .map(|(after, _)| *after)
                    .collect();
                for after in due {
                    let Some(text) = interrupts.remove(&after) else {
                        continue;
                    };
                    if commands
                        .send(SessionCommand::Correct { text })
                        .await
                        .is_err()
                    {
                        return interrupts.len() as u32;
                    }
                }
            }
            Ok(SessionEvent::Status { status }) if status.is_terminal() => break,
            Ok(_) => {}
        }
    }
    interrupts.len() as u32
}

/// Which kind of failure a terminal status represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureClass {
    /// Environment: transport, timeout, rate limit, HTTP status, desktop I/O.
    Infra,
    /// The agent's own failure: unusable output, stuck, or out of budget.
    Agent,
}

/// Classifies a failed run. Only transport, timeout, rate-limit and HTTP
/// status errors are infrastructure. The engine wraps model errors as
/// "model failed after one retry: {error}", and `ModelError`'s Display puts
/// transport errors under "transport error:" and HTTP statuses under
/// "server returned"; anything else (bad response, unsupported) is the
/// agent's failure.
#[must_use]
pub fn classify_reason(reason: &str) -> FailureClass {
    if let Some(rest) = reason.strip_prefix("model failed after one retry: ") {
        return if rest.starts_with("transport error") || rest.starts_with("server returned") {
            FailureClass::Infra
        } else {
            FailureClass::Agent
        };
    }
    if reason.contains("screen capture failed") || reason.contains("desktop action failed") {
        return FailureClass::Infra;
    }
    FailureClass::Agent
}

/// Classifies a terminal status, if it is a failure at all.
#[must_use]
pub fn classify_failure(status: &SessionStatus) -> Option<FailureClass> {
    let SessionStatus::Failed { reason } = status else {
        return None;
    };
    Some(classify_reason(reason))
}

fn status_name(status: &SessionStatus) -> &'static str {
    match status {
        SessionStatus::Done { .. } => "done",
        SessionStatus::NeedsUser { .. } => "needs_user",
        SessionStatus::Failed { .. } => "failed",
        SessionStatus::Cancelled => "cancelled",
        SessionStatus::Idle
        | SessionStatus::Running
        | SessionStatus::Paused
        | SessionStatus::AwaitingConfirmation { .. } => "running",
    }
}

/// Polls the screen until two captures agree, for at most five seconds.
async fn wait_screen_stable(backend: &dyn DesktopBackend) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let Ok(mut previous) = backend.capture().await else {
        return;
    };
    loop {
        if tokio::time::Instant::now() >= deadline {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        let Ok(current) = backend.capture().await else {
            return;
        };
        let changed = core_engine::screen_diff::changed_fraction(&previous.image, &current.image);
        previous = current;
        if changed < 0.002 {
            return;
        }
    }
}

/// Planner and decider latencies live in the run's trace file.
fn read_latencies(run_dir: &Path) -> (Vec<u64>, Vec<u64>) {
    let mut planner = Vec::new();
    let mut decider = Vec::new();
    let Ok(text) = fs::read_to_string(run_dir.join("trace.jsonl")) else {
        return (planner, decider);
    };
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(event) = value.get("event").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(ms) = value.get("latency_ms").and_then(serde_json::Value::as_u64) else {
            continue;
        };
        match event {
            "planner_response" => planner.push(ms),
            "decider_tick" => decider.push(ms),
            _ => {}
        }
    }
    (planner, decider)
}

/// Counts the trace events with one escalation reason in the run's trace
/// file. The trace is flushed event by event, so a finished engine has
/// written everything by the time this runs.
fn count_escalations(run_dir: &Path, reason: &str) -> u32 {
    let Ok(text) = fs::read_to_string(run_dir.join("trace.jsonl")) else {
        return 0;
    };
    let mut count = 0u32;
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let is_escalation =
            value.get("event").and_then(serde_json::Value::as_str) == Some("escalation");
        let matches_reason =
            value.get("reason").and_then(serde_json::Value::as_str) == Some(reason);
        if is_escalation && matches_reason {
            count += 1;
        }
    }
    count
}

/// Builds an infra result, keeping the run directory when one exists so the
/// attempt can still be debugged.
fn infra_result(
    scenario_id: &str,
    repeat: u32,
    status: &str,
    detail: &str,
    run_dir: Option<&Path>,
) -> RunResult {
    let mut result = RunResult::infra(scenario_id, repeat, status, detail);
    result.run_dir = run_dir.map(|path| path.display().to_string());
    result
}

/// Awaits the simulated user, which exits as soon as the engine does.
async fn join_user(handle: tokio::task::JoinHandle<u32>) -> u32 {
    match handle.await {
        Ok(undelivered) => undelivered,
        Err(error) => {
            tracing::warn!("simulated user task failed: {error}");
            0
        }
    }
}

/// One attempt, retried once when it fails for infrastructure reasons. The
/// first attempt's reason stays on the result so retries are visible.
async fn attempt_with_retry(
    sandbox: &Sandbox,
    scenario: &Scenario,
    config: &Config,
    policy: PolicyRequest<'_>,
    runs_dir: &Path,
    save_frames: bool,
    repeat: u32,
) -> RunOutcome {
    let first = attempt(
        sandbox,
        scenario,
        config,
        policy,
        runs_dir,
        save_frames,
        repeat,
    )
    .await;
    let needs_retry = match &first {
        Ok(outcome) => outcome.infra,
        // Sandbox and engine errors are infrastructure too.
        Err(_) => true,
    };
    if !needs_retry {
        return match first {
            Ok(outcome) => outcome,
            Err(error) => RunOutcome {
                result: infra_result(
                    &scenario.id,
                    repeat,
                    "sandbox_error",
                    &error.to_string(),
                    None,
                ),
                infra: true,
            },
        };
    }
    let first_reason = match &first {
        Ok(outcome) => outcome
            .result
            .failed_checks
            .first()
            .cloned()
            .unwrap_or_default(),
        Err(error) => error.to_string(),
    };
    let mut outcome = match attempt(
        sandbox,
        scenario,
        config,
        policy,
        runs_dir,
        save_frames,
        repeat,
    )
    .await
    {
        Ok(retry) => retry,
        Err(retry_error) => RunOutcome {
            result: infra_result(
                &scenario.id,
                repeat,
                "sandbox_error",
                &format!("{first_reason}; retry: {retry_error}"),
                None,
            ),
            infra: true,
        },
    };
    outcome.result.retried = true;
    outcome.result.retry_reason = Some(first_reason);
    outcome
}

/// Parses the cluster Job's SHARD_INDEX/SHARD_COUNT. Unset means every unit.
fn shard_filter(index: Option<String>, count: Option<String>) -> Result<Option<(usize, usize)>> {
    match (index, count) {
        (None, None) => Ok(None),
        (Some(index), Some(count)) => {
            let index: usize = index
                .parse()
                .map_err(|_| anyhow!("SHARD_INDEX must be a number, got {index:?}"))?;
            let count: usize = count
                .parse()
                .map_err(|_| anyhow!("SHARD_COUNT must be a number, got {count:?}"))?;
            if count == 0 {
                bail!("SHARD_COUNT must be at least 1");
            }
            if index >= count {
                bail!("SHARD_INDEX {index} is not below SHARD_COUNT {count}");
            }
            Ok(Some((index, count)))
        }
        _ => bail!("SHARD_INDEX and SHARD_COUNT must be set together"),
    }
}

fn read_shard() -> Result<Option<(usize, usize)>> {
    shard_filter(
        std::env::var("SHARD_INDEX").ok(),
        std::env::var("SHARD_COUNT").ok(),
    )
}

/// True when this (repeat, scenario) unit belongs to the shard.
fn unit_in_shard(unit: usize, shard: Option<(usize, usize)>) -> bool {
    shard.is_none_or(|(index, count)| unit % count == index)
}

/// The progress line for one finished unit.
fn unit_line(unit: usize, total: usize, result: &RunResult) -> String {
    let marker = if result.infra_error {
        "infra"
    } else if result.passed {
        "pass"
    } else {
        "FAIL"
    };
    let mut line = format!(
        "unit {unit}/{total} repeat {} {} {marker} ({} {}ms",
        result.repeat, result.scenario_id, result.status, result.duration_ms
    );
    if let Some(reason) = &result.retry_reason {
        line.push_str(&format!("; retried, first failure: {reason}"));
    }
    if result.interrupt_not_delivered > 0 {
        line.push_str(&format!(
            "; {} interrupt(s) not delivered",
            result.interrupt_not_delivered
        ));
    }
    line.push(')');
    line
}

/// Whether a policy asks the decision model, so that it must be healthy.
/// The ahead policy is not listed: its part B works without a decider and
/// only needs one when `[engine] ahead_end` is on with a decider set; the
/// run command checks that case itself.
pub(crate) fn needs_decider(policy: EnginePolicy) -> bool {
    matches!(
        policy,
        EnginePolicy::Split | EnginePolicy::Replay | EnginePolicy::Delegate | EnginePolicy::Loops
    )
}

/// Whether an ahead run asks the decision model: part B on, and a decider
/// configured to answer it.
pub(crate) fn ahead_needs_decider(policy: EnginePolicy, config: &Config) -> bool {
    policy == EnginePolicy::Ahead
        && config.engine.ahead_end
        && config.decider.kind != DeciderKind::Off
}

/// The policy a run uses: the `--policy` flag when given, else the config.
fn selected_policy(flag: Option<&str>, from_config: EnginePolicy) -> Result<EnginePolicy> {
    match flag {
        None => Ok(from_config),
        Some("direct") => Ok(EnginePolicy::Direct),
        Some("split") => Ok(EnginePolicy::Split),
        Some("growing") => Ok(EnginePolicy::Growing),
        Some("replay") => Ok(EnginePolicy::Replay),
        Some("delegate") => Ok(EnginePolicy::Delegate),
        Some("loops") => Ok(EnginePolicy::Loops),
        Some("ahead") => Ok(EnginePolicy::Ahead),
        Some(other) => {
            bail!(
                "unknown policy {other:?}; expected direct, split, growing, replay, delegate, \
                 loops or ahead"
            )
        }
    }
}

/// The `bench run` command: lint, then interleaved repeats over the scenarios.
pub async fn run_command(options: RunOptions) -> Result<()> {
    use crate::scorecard::{
        HiddenUnit, Scorecard, compute_totals, compute_totals_units, render_table, utc_timestamp,
    };

    if std::env::var("HELLO_SANDBOX").ok().as_deref() != Some("1") {
        bail!(
            "bench run refuses to drive a desktop unless HELLO_SANDBOX=1; \
             start it inside the sandbox"
        );
    }
    let config_path = options
        .config_path
        .clone()
        .unwrap_or_else(|| "config.toml".into());
    if options.config_path.is_some() && !config_path.exists() {
        bail!("config file {} does not exist", config_path.display());
    }
    let config =
        Config::load(&config_path).map_err(|error| anyhow!("could not load config: {error}"))?;

    let reasons = crate::lint::lint_built_in(&config);
    if !reasons.is_empty() {
        for reason in &reasons {
            eprintln!("lint: {reason}");
        }
        bail!("lint failed; fix the prompts before running");
    }

    // Pick the policy and build the card header up front: a split run without
    // a decider must fail here with one clear error, not per task.
    let policy = selected_policy(options.policy.as_deref(), config.engine.policy)?;
    let git_sha = std::env::var("GIT_SHA").unwrap_or_default();
    let mut card =
        Scorecard::from_config(&options.label, &utc_timestamp(), &git_sha, policy, &config)?;
    card.hide_details = options.hide_details;

    // A split run first asks the decision model one small question: a decider
    // that is down must stop the run before any scenario does. An ahead run
    // with part B on is checked the same way. The probe details name the
    // failing rows; keys and URLs are redacted by the model clients before
    // they ever get here.
    let decider_run = needs_decider(policy) || ahead_needs_decider(policy, &config);
    if decider_run {
        crate::health::ensure_decider(&config).await?;
    }

    let mut scenarios = crate::scenario::load_scenarios(&options.scenarios_dir)?;
    if !options.only.is_empty() {
        scenarios.retain(|scenario| options.only.contains(&scenario.id));
        if scenarios.is_empty() {
            bail!("--only matched no scenario ids");
        }
    }

    let sandbox = Sandbox::localhost()?;
    let shard = read_shard()?;
    let scenario_count = scenarios.len();
    // Each (repeat, scenario) pair is one unit, in repeat-major order.
    let total_units =
        scenario_count * usize::try_from(options.repeats.max(1)).unwrap_or(usize::MAX);

    // Holdout runs live in a temp dir that is deleted at the end, so the
    // cluster job cannot bundle their traces, reports or summaries.
    let temp_runs = if options.hide_details {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let path =
            std::env::temp_dir().join(format!("bench-holdout-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path)
            .with_context(|| format!("could not create {}", path.display()))?;
        Some(path)
    } else {
        None
    };
    let runs_dir = temp_runs
        .clone()
        .unwrap_or_else(|| PathBuf::from(&config.recorder.dir));

    let save_frames = !options.hide_details;
    let mut interrupted = false;
    // Three infrastructure runs in a row pause the run and check the models;
    // the checker talks to the live planner (and the decider on split).
    let model_health = crate::health::ModelHealth {
        config: config.clone(),
        split: decider_run,
    };
    let mut breaker = crate::health::InfraBreaker::new(
        crate::health::HealthGate::default(),
        Arc::new(model_health),
    );
    let mut gave_up: Option<String> = None;

    'outer: for unit in 0..total_units {
        if !unit_in_shard(unit, shard) {
            continue;
        }
        let repeat = u32::try_from(unit / scenario_count).unwrap_or(u32::MAX) + 1;
        let scenario = &scenarios[unit % scenario_count];
        let outcome = tokio::select! {
            outcome = attempt_with_retry(
                &sandbox,
                scenario,
                &config,
                PolicyRequest {
                    kind: policy,
                    recipes_dir: options.recipes.as_deref(),
                },
                &runs_dir,
                save_frames,
                repeat,
            ) => outcome,
            _ = tokio::signal::ctrl_c() => {
                interrupted = true;
                break 'outer;
            }
        };
        let infra = outcome.result.infra_error;
        if options.hide_details {
            // A holdout run must not leak ids, goals or per-run results.
            println!("unit {}/{} finished", unit + 1, total_units);
            card.hidden_units.push(HiddenUnit::from(&outcome.result));
        } else {
            println!("{}", unit_line(unit + 1, total_units, &outcome.result));
            card.results.push(outcome.result);
        }
        let checked = tokio::select! {
            checked = breaker.after_unit(infra) => checked,
            _ = tokio::signal::ctrl_c() => {
                interrupted = true;
                break 'outer;
            }
        };
        if let Err(error) = checked {
            // The models never came back: stop, keep the results finished so
            // far, and leave a clear message for the log.
            gave_up = Some(error.to_string());
            break 'outer;
        }
    }
    if interrupted {
        eprintln!("interrupted: writing the results finished so far");
    }
    if let Some(message) = &gave_up {
        card.notes.push(message.clone());
    }
    if let Some(path) = &temp_runs
        && let Err(error) = fs::remove_dir_all(path)
    {
        tracing::warn!(
            "could not remove holdout runs dir {}: {error}",
            path.display()
        );
    }

    // The totals count the system prompt of the policy that actually ran.
    let system_prompt = match policy {
        EnginePolicy::Direct | EnginePolicy::Growing => core_engine::direct::SYSTEM_PROMPT,
        EnginePolicy::Split => core_engine::split::SYSTEM_PROMPT,
        EnginePolicy::Replay => core_engine::replay::REPLAY_SYSTEM_PROMPT,
        EnginePolicy::Delegate => core_engine::delegate::SYSTEM_PROMPT,
        EnginePolicy::Loops => core_engine::loops::LOOPS_SYSTEM_PROMPT,
        // The full ahead prompt, both parts; a run with one part off uses
        // a shorter one, and the estimate stays close.
        EnginePolicy::Ahead => core_engine::ahead::SYSTEM_PROMPT,
    };
    let system_prompt_tokens = u32::try_from(system_prompt.chars().count() / 4).unwrap_or_default();
    card.totals = if options.hide_details {
        compute_totals_units(&card.hidden_units, system_prompt_tokens)
    } else {
        compute_totals(&card.results, system_prompt_tokens)
    };
    println!("{}", render_table(&card));
    match &options.out {
        Some(path) => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(parent)
                    .with_context(|| format!("could not create {}", parent.display()))?;
            }
            let json = serde_json::to_vec_pretty(&card)
                .map_err(|error| anyhow!("could not encode the scorecard: {error}"))?;
            fs::write(path, json).with_context(|| format!("could not write {}", path.display()))?;
            eprintln!("scorecard written to {}", path.display());
        }
        None => {
            let json = serde_json::to_string_pretty(&card)
                .map_err(|error| anyhow!("could not encode the scorecard: {error}"))?;
            println!("{json}");
        }
    }
    if let Some(message) = gave_up {
        // The card above holds everything finished so far; the run itself
        // failed, so the exit code must say so too.
        bail!("{message}");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
