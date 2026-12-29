//! `agent run "<goal>"`: one goal on the desktop, with live status lines.

use std::{
    fs,
    io::{IsTerminal, Write},
    path::Path,
    sync::Arc,
};

use agent_types::{
    ChatModel, Config, Decider, SessionCommand, SessionEvent, SessionStatus, TraceEvent,
    config::{DeciderKind, EnginePolicy},
};
use anyhow::{Result, anyhow};
use core_engine::{
    DirectPolicy, Engine, GrowingPolicy, Policy, ReplayPolicy, SplitConfig, SplitPolicy,
    replay::Recipe,
};
use flight_recorder::FileRecorder;
use model_clients::{chat_decider::decider_from_config, planner::ChatClient};
use tokio::sync::{broadcast, mpsc};

/// Runs the goal and returns the exit code: 0 only when the agent is done.
pub async fn run(
    goal: &str,
    yes: bool,
    display: Option<&str>,
    recipe: Option<&Path>,
    config: &Config,
) -> Result<u8> {
    // The policy comes before the desktop connect and before any warning
    // about the desktop: a config that cannot run (split with no decider,
    // an unusable [planner], or a --recipe that is missing, broken or has
    // no decision model) must fail with one clear sentence, before the
    // portal dialog opens or the mouse moves. A --recipe for another goal
    // is not a failure: one line says so and the run goes on without it.
    let policy = match recipe {
        Some(path) => recipe_policy(config, goal, path)?,
        None => build_policy(config)?,
    };
    warn_about_real_desktop();
    // The recipient look is optional: it asks only when the check is on
    // and the config names a decider.
    let recipient_decider = recipient_look_decider(config)?;
    // The connect runs on a plain thread (see `connect_backend`); awaiting
    // it here keeps the run's own task free while the portal consent dialog
    // is open.
    let backend = super::connect_backend(display).await?;
    let recorder = Arc::new(
        FileRecorder::create(Path::new(&config.recorder.dir), goal).map_err(|error| {
            anyhow!(
                "could not create a run directory under {}: {error}. Check that the directory exists and is writable, then try again.",
                config.recorder.dir
            )
        })?,
    );
    let run_dir = recorder.run_dir().to_path_buf();
    eprintln!("recording to {}", run_dir.display());

    // The engine reads its planner effort from the config's normal effort.
    let mut engine_config = config.engine.clone();
    engine_config.effort = config.planner.effort;
    let mut engine = Engine::new(backend, policy, recorder.clone(), engine_config)
        .with_recipient_decider(recipient_decider);
    let (command_tx, mut command_rx) = mpsc::channel(16);
    let events = broadcast::channel(64).0;
    let mut statuses = events.subscribe();
    watch_for_ctrl_c(command_tx.clone());

    let running = engine.run(goal, &mut command_rx, &events);
    tokio::pin!(running);
    let final_status = watch_run(&mut running, &mut statuses, &command_tx, yes).await;
    // Writes summary.json; the run itself has already finished.
    recorder.finish(None);

    let code = match &final_status {
        SessionStatus::Done { message } => {
            println!("{message}");
            0
        }
        SessionStatus::NeedsUser { question } => {
            println!("The agent needs something only you can give: {question}");
            1
        }
        SessionStatus::Failed { reason } => {
            println!("The run failed: {reason}");
            1
        }
        SessionStatus::Cancelled => {
            println!("The run was cancelled.");
            1
        }
        other => {
            println!("The run ended in an unexpected state: {other:?}");
            1
        }
    };
    match flight_recorder::write_html_report(&run_dir) {
        Ok(report) => println!("report: {}", report.display()),
        Err(error) => eprintln!("The run finished, but the report could not be written: {error}"),
    }
    println!("run directory: {}", run_dir.display());
    Ok(code)
}

/// Builds the policy the config asks for: `direct`, `growing`, or `split`
/// with the decider the config names. Fails with a sentence that names the setting to
/// fix when the config cannot produce one. The service factory uses the same
/// function, so both entry points decide the same way.
pub(crate) fn build_policy(config: &Config) -> Result<Box<dyn Policy>> {
    if config.engine.policy == EnginePolicy::Replay {
        anyhow::bail!(
            "policy \"replay\" needs a recipe: pass one with `agent run \"<goal>\" --recipe FILE`, built with `agent recipe RUN_DIR`."
        );
    }
    let client = ChatClient::new(&config.planner).map_err(|error| {
        anyhow!(
            "could not set up the planner client: {error}. Check the [planner] section of the config and the PLANNER_* environment variables, then try again."
        )
    })?;
    let planner: Arc<dyn ChatModel> = Arc::new(client);
    match config.engine.policy {
        EnginePolicy::Direct => {
            // The aim check is optional: without a decider it builds, off.
            let aim = valen_aim_decider(config, &planner)?;
            Ok(Box::new(
                DirectPolicy::new(planner)
                    .with_refuse_repeats(config.engine.refuse_repeats)
                    .with_valen_aim(aim, config.engine.valen_aim)
                    .with_type_at_cursor(config.engine.type_at_cursor)
                    .with_one_step_typing(config.engine.one_step_typing),
            ))
        }
        EnginePolicy::Growing => Ok(Box::new(growing_policy(planner, config)?)),
        EnginePolicy::Split => {
            let decider = decider_from_config(config, Arc::clone(&planner)).map_err(|error| {
                anyhow!(
                    "could not set up the decider: {error}. Check the [decider] section of the config and the DECIDER_KIND environment variable, then try again."
                )
            })?;
            Ok(Box::new(SplitPolicy::new(
                planner,
                decider,
                SplitConfig::default(),
            )))
        }
        EnginePolicy::Replay => {
            anyhow::bail!(
                "policy \"replay\" needs a recipe: pass one with `agent run \"<goal>\" --recipe FILE`, built with `agent recipe RUN_DIR`."
            )
        }
    }
}

/// The replay policy `agent run --recipe` uses: the recipe from the file,
/// the decision model the config names, and a growing partner built by the
/// one function the growing policy itself uses, so every growing option
/// applies to it. A recipe for another goal is not used: one line says so
/// and the run goes on without it, the planner doing every step. Fails
/// with one clear sentence when the file is missing or broken, or when the
/// config names no decision model; it runs before the desktop is touched.
pub(crate) fn recipe_policy(config: &Config, goal: &str, path: &Path) -> Result<Box<dyn Policy>> {
    let text = fs::read_to_string(path).map_err(|error| {
        anyhow!(
            "could not read the recipe {}: {error}. Build one with `agent recipe RUN_DIR`, then pass it with --recipe.",
            path.display()
        )
    })?;
    let recipe: Recipe = serde_json::from_str(&text).map_err(|error| {
        anyhow!(
            "the recipe {} is not a valid recipe file: {error}. Build one with `agent recipe RUN_DIR`, then pass it with --recipe.",
            path.display()
        )
    })?;
    // The recipe is used for its own goal only: for another goal the run
    // goes on without it, and the planner does every step.
    let used = recipe.is_for(goal);
    if !used {
        eprintln!("{}", other_goal_notice(&recipe.goal));
    }
    let planner: Arc<dyn ChatModel> = Arc::new(ChatClient::new(&config.planner).map_err(
        |error| {
            anyhow!(
                "could not set up the planner client: {error}. Check the [planner] section of the config and the PLANNER_* environment variables, then try again."
            )
        },
    )?);
    // The replay policy checks every step with a decision model; without
    // one there is nothing to check with.
    if config.decider.kind == DeciderKind::Off {
        anyhow::bail!(
            "the replay policy needs a decision model: set [decider] kind to \"chat\" or \"valen\" (or set DECIDER_KIND), then try again."
        );
    }
    let decider = decider_from_config(config, Arc::clone(&planner)).map_err(|error| {
        anyhow!(
            "could not set up the decider: {error}. Check the [decider] section of the config and the DECIDER_KIND environment variable, then try again."
        )
    })?;
    let partner: Box<dyn Policy> = Box::new(growing_policy(Arc::clone(&planner), config)?);
    Ok(Box::new(ReplayPolicy::new(
        decider,
        used.then_some(recipe),
        partner,
    )))
}

/// The one line `agent run` prints on stderr when `--recipe FILE` holds a
/// recipe for another goal: the recipe is not used, and the planner does
/// every step.
fn other_goal_notice(recipe_goal: &str) -> String {
    format!("The recipe is for another goal (\"{recipe_goal}\"), so it is not used.")
}

/// The growing policy one run uses: the aim check optional, every growing
/// option wired from the config.
fn growing_policy(planner: Arc<dyn ChatModel>, config: &Config) -> Result<GrowingPolicy> {
    // The aim check is optional: without a decider it builds, off.
    let aim = valen_aim_decider(config, &planner)?;
    Ok(GrowingPolicy::new(planner, config.engine.max_images)
        .with_keep_images(config.engine.keep_images)
        .with_type_at_cursor(config.engine.type_at_cursor)
        .with_one_step_typing(config.engine.one_step_typing)
        .with_retry_lost_click(config.engine.retry_lost_click)
        .with_valen_aim(aim, config.engine.valen_aim))
}

/// The decider the direct and growing policies aim with when
/// `[engine] valen_aim` is on and the config gives one; `None` otherwise,
/// which keeps the aim check off, with one warning from the policy.
fn valen_aim_decider(
    config: &Config,
    planner: &Arc<dyn ChatModel>,
) -> Result<Option<Arc<dyn Decider>>> {
    if !config.engine.valen_aim || config.decider.kind == DeciderKind::Off {
        return Ok(None);
    }
    decider_from_config(config, Arc::clone(planner))
        .map(Some)
        .map_err(|error| {
            anyhow!("could not set up the decider: {error}. Check the [decider] section of the config and the DECIDER_KIND environment variable, then try again.")
        })
}

/// The decider the recipient look asks when `[engine] check_recipient` is
/// on and the config gives one; `None` otherwise, which keeps every
/// Enter and Tab as today. The service run uses the same function, so
/// both entry points decide the same way.
pub(crate) fn recipient_look_decider(config: &Config) -> Result<Option<Arc<dyn Decider>>> {
    if !config.engine.check_recipient || config.decider.kind == DeciderKind::Off {
        return Ok(None);
    }
    let planner: Arc<dyn ChatModel> = Arc::new(
        ChatClient::new(&config.planner).map_err(|error| {
            anyhow!(
                "could not set up the planner client: {error}. Check the [planner] section of the config and the PLANNER_* environment variables, then try again."
            )
        })?,
    );
    decider_from_config(config, planner)
        .map(Some)
        .map_err(|error| {
            anyhow!("could not set up the decider: {error}. Check the [decider] section of the config and the DECIDER_KIND environment variable, then try again.")
        })
}

/// The run moves the real mouse unless we are inside the sandbox.
fn warn_about_real_desktop() {
    if std::env::var("HELLO_SANDBOX").ok().as_deref() == Some("1") {
        return;
    }
    eprintln!("This run will move the real mouse and keyboard on this desktop.");
    eprintln!("To take control back at any time, press Escape twice, or press Ctrl-C here.");
}

/// Ctrl-C cancels the run cleanly; a second press forces the process out.
fn watch_for_ctrl_c(command_tx: mpsc::Sender<SessionCommand>) {
    tokio::spawn(async move {
        let mut presses = 0u32;
        loop {
            if tokio::signal::ctrl_c().await.is_err() {
                return;
            }
            presses += 1;
            if presses == 1 {
                eprintln!(
                    "Cancelling the run; it stops after the current step. Press Ctrl-C again to force quit."
                );
                let _ = command_tx.send(SessionCommand::Cancel).await;
            } else {
                eprintln!("Forcing exit.");
                std::process::exit(130);
            }
        }
    });
}

/// Drives the engine until it stops: prints status changes, answers
/// confirmations and hands the final status back.
async fn watch_run(
    running: &mut std::pin::Pin<&mut impl std::future::Future<Output = SessionStatus>>,
    statuses: &mut broadcast::Receiver<SessionEvent>,
    command_tx: &mpsc::Sender<SessionCommand>,
    yes: bool,
) -> SessionStatus {
    let mut last: Option<SessionStatus> = None;
    loop {
        tokio::select! {
            status = &mut *running => return status,
            event = statuses.recv() => {
                let event = match event {
                    Ok(event) => event,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => {
                        return SessionStatus::Failed {
                            reason: "the engine stopped reporting status".into(),
                        };
                    }
                };
                match event {
                    SessionEvent::Status { status } => {
                        if last.as_ref() == Some(&status) {
                            continue;
                        }
                        last = Some(status.clone());
                        report_status(&status);
                        if let SessionStatus::AwaitingConfirmation { question } = &status {
                            let approved = ask_confirmation(question, yes);
                            let _ = command_tx.send(SessionCommand::Confirm { approved }).await;
                        }
                    }
                    SessionEvent::Trace { event } => report_trace(&event),
                }
            }
        }
    }
}

/// One line per status change. Final states are reported by `run` itself.
fn report_status(status: &SessionStatus) {
    match status {
        SessionStatus::Running => eprintln!("Running..."),
        SessionStatus::Paused => eprintln!("Paused."),
        SessionStatus::AwaitingConfirmation { question } => {
            eprintln!("The agent asks: {question}");
        }
        SessionStatus::Idle
        | SessionStatus::Done { .. }
        | SessionStatus::NeedsUser { .. }
        | SessionStatus::Failed { .. }
        | SessionStatus::Cancelled => {}
    }
}

/// Keeps the live feed small: actions, escalations, user updates and notices.
fn report_trace(event: &TraceEvent) {
    match event {
        TraceEvent::ActionExec {
            tick,
            action,
            target,
            took_ms,
        } => eprintln!(
            "tick {tick}: {} \"{target}\" ({took_ms} ms)",
            core_engine::policy::action_label(action)
        ),
        TraceEvent::Escalation { tick, reason } => {
            eprintln!("tick {tick}: escalated: {reason}");
        }
        TraceEvent::UserUpdate { text } => eprintln!("user: {text}"),
        TraceEvent::Notice { text } => eprintln!("notice: {text}"),
        TraceEvent::Error { message } => eprintln!("error: {message}"),
        _ => tracing::debug!(event = ?event, "run event"),
    }
}

/// Asks on the terminal whether a risky step may happen. Without a terminal
/// the answer is no; `--yes` approves everything.
fn ask_confirmation(question: &str, yes: bool) -> bool {
    if yes {
        eprintln!("Auto-approved with --yes: {question}");
        return true;
    }
    if !std::io::stdin().is_terminal() {
        eprintln!("No terminal to ask on, so the answer is no.");
        return false;
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    match std::io::stdin().read_line(&mut answer) {
        Ok(_) => {
            let answer = answer.trim();
            answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes")
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_engine::replay::{RecipeAction, RecipeStep};

    /// The default config with the growing policy selected. Building a
    /// policy makes no request, so the default planner config builds here.
    fn growing_config() -> Config {
        let mut config = Config::default();
        config.engine.policy = EnginePolicy::Growing;
        config
    }

    /// A valid recipe file with one step, written to `path`.
    fn write_recipe(path: &Path) {
        let recipe = Recipe {
            goal: "repeat the task".into(),
            steps: vec![RecipeStep::new(
                RecipeAction::new("click"),
                "a button",
                false,
            )],
        };
        fs::write(path, serde_json::to_string(&recipe).unwrap()).unwrap();
    }

    /// The error `recipe_policy` ends with for a config and file that
    /// cannot build a policy; panics when one builds anyway.
    fn recipe_error(config: &Config, goal: &str, path: &Path) -> anyhow::Error {
        match recipe_policy(config, goal, path) {
            Ok(_) => panic!("the policy must not build here"),
            Err(error) => error,
        }
    }

    #[test]
    fn recipe_policy_needs_a_readable_file_and_a_decision_model() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::default();
        // A missing file ends with one sentence that names --recipe.
        let missing = dir.path().join("gone.json");
        let error = recipe_error(&config, "repeat the task", &missing);
        assert!(
            error.to_string().contains("--recipe"),
            "the missing-file sentence must name --recipe: {error}"
        );
        // A broken file ends the same way.
        let broken = dir.path().join("broken.json");
        fs::write(&broken, "not a recipe").unwrap();
        let error = recipe_error(&config, "repeat the task", &broken);
        assert!(
            error.to_string().contains("not a valid recipe file"),
            "the broken-file sentence must say so: {error}"
        );
        // A valid file but no decision model in the config: one sentence
        // that names the setting to fix.
        let good = dir.path().join("good.json");
        write_recipe(&good);
        let error = recipe_error(&config, "repeat the task", &good);
        assert!(
            error.to_string().contains("decision model"),
            "the no-decider sentence must name it: {error}"
        );
    }

    #[test]
    fn recipe_policy_builds_replay_with_the_config_options() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good.json");
        write_recipe(&good);
        let mut config = Config::default();
        config.decider.kind = DeciderKind::Chat;
        // The policy built with --recipe is "replay", whatever the config's
        // own policy says. Its turns the recipe does not answer go to a
        // growing partner, built with the config's growing options.
        config.engine.policy = EnginePolicy::Growing;
        let built = recipe_policy(&config, "repeat the task", &good).unwrap();
        assert_eq!(built.name(), "replay");
    }

    #[test]
    fn a_recipe_for_another_goal_still_builds_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good.json");
        write_recipe(&good);
        let mut config = Config::default();
        config.decider.kind = DeciderKind::Chat;
        // The goal differs from the recipe's: the run goes on without the
        // recipe, and the planner does every step.
        let built = recipe_policy(&config, "another goal", &good).unwrap();
        assert_eq!(built.name(), "replay");
    }

    #[test]
    fn the_other_goal_notice_names_the_recipe_goal() {
        assert_eq!(
            other_goal_notice("send the report"),
            "The recipe is for another goal (\"send the report\"), so it is not used."
        );
    }

    #[test]
    fn growing_builds_the_aim_check_with_and_without_a_decider() {
        // The option on with a decider: the policy builds with the aim
        // check wired.
        let mut config = growing_config();
        config.engine.valen_aim = true;
        config.decider.kind = DeciderKind::Valen;
        assert_eq!(build_policy(&config).unwrap().name(), "growing");
        // The option on without a decider: it still builds; the aim check
        // stays off inside the policy.
        config.decider.kind = DeciderKind::Off;
        assert_eq!(build_policy(&config).unwrap().name(), "growing");
        // The option off: plain growing, with or without a decider.
        config.engine.valen_aim = false;
        assert_eq!(build_policy(&config).unwrap().name(), "growing");
        config.decider.kind = DeciderKind::Valen;
        assert_eq!(build_policy(&config).unwrap().name(), "growing");
    }

    #[test]
    fn the_one_step_typing_option_wires_into_the_prompts() {
        let mut config = Config::default();
        config.engine.policy = EnginePolicy::Direct;
        // Both typing options are on by default now; pin them off so the
        // first half of the test still checks the base instructions.
        config.engine.type_at_cursor = false;
        config.engine.one_step_typing = false;
        // The option off: the base instructions.
        let built = build_policy(&config).unwrap();
        assert_eq!(built.system_prompt(), core_engine::direct::SYSTEM_PROMPT);
        // The option on: the direct policy carries the sentence at the end
        // of the "type" line.
        config.engine.one_step_typing = true;
        let built = build_policy(&config).unwrap();
        assert_eq!(
            built.system_prompt(),
            core_engine::direct::system_prompt(false, true)
        );
        let line = built
            .system_prompt()
            .lines()
            .find(|line| line.starts_with("- \"type\" fills a text field"))
            .unwrap();
        assert!(line.ends_with(core_engine::direct::ONE_STEP_TYPING_TEXT));
        // The growing policy builds the same prompt with the option on.
        config.engine.policy = EnginePolicy::Growing;
        let built = build_policy(&config).unwrap();
        assert_eq!(
            built.system_prompt(),
            core_engine::direct::system_prompt(false, true)
        );
    }
}
