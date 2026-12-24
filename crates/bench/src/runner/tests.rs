// Test fixtures use unwrap to keep the assertions readable.
#![allow(clippy::unwrap_used)]

use std::{fs, sync::Arc};

use agent_types::{
    Action, ChatModel, ModelError, SessionCommand, SessionEvent, SessionStatus, TraceEvent, Usage,
    config::{Config, DeciderKind, EnginePolicy, PlannerConfig},
};
use model_clients::planner::ChatClient;
use tokio::sync::{broadcast, mpsc};

use super::{
    FailureClass, UserPlan, build_policy, build_policy_for_scenario, classify_reason,
    count_escalations, counts_towards_score, growing_recipe_hint, play_user,
    recipient_look_decider, selected_policy, senior_model, shard_filter, unit_in_shard,
};

/// A minimal recipe JSON, for the lookup tests below.
const RECIPE_JSON: &str = r#"{"goal":"Read Alex Moreno's email about the team offsite","steps":[{"action":{"kind":"click"},"target":"Alex Moreno - team offsite","risky":false}]}"#;

#[test]
fn each_attempt_gets_a_policy_that_matches_the_config() {
    // A real client with the default config: building it makes no request.
    let planner: Arc<dyn ChatModel> = Arc::new(ChatClient::new(&PlannerConfig::default()).unwrap());
    let direct = build_policy(EnginePolicy::Direct, &planner, &Config::default()).unwrap();
    assert_eq!(direct.name(), "direct");

    // The chat decider rides on the planner client.
    let mut config = Config::default();
    config.decider.kind = DeciderKind::Chat;
    let split = build_policy(EnginePolicy::Split, &planner, &config).unwrap();
    assert_eq!(split.name(), "split");

    // Valen builds its own client from the [decider] section, and every
    // attempt builds its own policy because SplitPolicy keeps state.
    config.decider.kind = DeciderKind::Valen;
    let first = build_policy(EnginePolicy::Split, &planner, &config).unwrap();
    let second = build_policy(EnginePolicy::Split, &planner, &config).unwrap();
    assert_eq!(first.name(), "split");
    assert_eq!(second.name(), "split");
    let replay = build_policy(EnginePolicy::Replay, &planner, &config).unwrap();
    assert_eq!(replay.name(), "replay");

    // A split without a decider never builds, even if the up-front check
    // in run_command were bypassed.
    config.decider.kind = DeciderKind::Off;
    assert!(build_policy(EnginePolicy::Split, &planner, &config).is_err());
    assert!(build_policy(EnginePolicy::Replay, &planner, &config).is_err());
}

#[test]
fn the_growing_recipe_hint_follows_the_option_and_the_files() {
    let dir = tempfile::tempdir().unwrap();
    // The sibling's recipe, named the way the evals recipes are named.
    fs::write(dir.path().join("mail-read-q4-report-sib.json"), RECIPE_JSON).unwrap();
    // The option off: no hint, even with a recipe file for the scenario.
    assert!(
        growing_recipe_hint(
            &Config::default(),
            Some(dir.path()),
            Some("mail-read-q4-report-sib")
        )
        .unwrap()
        .is_none()
    );
    // The option on: the sibling finds the recipe of its own id, the same
    // lookup the replay policy uses.
    let mut config = Config::default();
    config.engine.recipe_hint = true;
    let recipe = growing_recipe_hint(&config, Some(dir.path()), Some("mail-read-q4-report-sib"))
        .unwrap()
        .unwrap();
    assert_eq!(
        recipe.goal,
        "Read Alex Moreno's email about the team offsite"
    );
    // A scenario without a recipe file runs as plain growing.
    assert!(
        growing_recipe_hint(&config, Some(dir.path()), Some("mail-read-q4-report"))
            .unwrap()
            .is_none()
    );
    // A recipe that cannot be read is an error, as for replay.
    fs::write(dir.path().join("broken.json"), "not json").unwrap();
    assert!(growing_recipe_hint(&config, Some(dir.path()), Some("broken")).is_err());
}

#[test]
fn growing_builds_with_a_recipe_when_the_option_is_on() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("task-sib.json"), RECIPE_JSON).unwrap();
    fs::write(dir.path().join("broken.json"), "not json").unwrap();
    let planner: Arc<dyn ChatModel> = Arc::new(ChatClient::new(&PlannerConfig::default()).unwrap());
    let mut config = Config::default();
    config.engine.recipe_hint = true;
    // With a recipe and without one both build the growing policy; the
    // scenario without a file stays plain.
    for scenario in ["task-sib", "task-without"] {
        let policy = build_policy_for_scenario(
            EnginePolicy::Growing,
            &planner,
            &config,
            Some(scenario),
            Some(dir.path()),
        )
        .unwrap();
        assert_eq!(policy.name(), "growing");
    }
    // A recipe that cannot be read stops the build before the run.
    assert!(
        build_policy_for_scenario(
            EnginePolicy::Growing,
            &planner,
            &config,
            Some("broken"),
            Some(dir.path()),
        )
        .is_err()
    );
}

#[test]
fn the_growing_policy_builds_the_senior_from_the_config() {
    let planner: Arc<dyn ChatModel> = Arc::new(ChatClient::new(&PlannerConfig::default()).unwrap());
    // The option off: plain growing builds, as before.
    let plain = build_policy(EnginePolicy::Growing, &planner, &Config::default()).unwrap();
    assert_eq!(plain.name(), "growing");
    // The option on: the build sets up a second client from the same
    // planner config with only the model name replaced, and the policy
    // builds with it. Building makes no request.
    let mut config = Config::default();
    config.engine.senior_model = "big-slow-senior".into();
    let policy = build_policy(EnginePolicy::Growing, &planner, &config).unwrap();
    assert_eq!(policy.name(), "growing");
}

#[test]
fn the_senior_client_replaces_only_the_model_name() {
    // The option off: no senior client.
    assert!(senior_model(&Config::default()).unwrap().is_none());
    // The option on: a client from a copy of the planner config with the
    // model name replaced; every other setting stays the planner's. The
    // client's Debug shows the model name.
    let mut config = Config::default();
    config.planner.base_url = "http://127.0.0.1:9/v1".into();
    config.planner.temperature = 0.5;
    config.engine.senior_model = "big-slow-senior".into();
    let senior = senior_model(&config).unwrap().unwrap();
    // The client is named after the model the config gives the senior.
    assert_eq!(senior.name(), "big-slow-senior");
    // The planner config itself stays untouched.
    assert_ne!(config.planner.model, "big-slow-senior");
}

#[test]
fn growing_builds_the_aim_check_with_and_without_a_decider() {
    let planner: Arc<dyn ChatModel> = Arc::new(ChatClient::new(&PlannerConfig::default()).unwrap());
    // The option on with a decider: the policy builds with the aim check.
    let mut config = Config::default();
    config.engine.valen_aim = true;
    config.decider.kind = DeciderKind::Valen;
    let policy = build_policy(EnginePolicy::Growing, &planner, &config).unwrap();
    assert_eq!(policy.name(), "growing");
    // The option on without a decider: it still builds; the aim check
    // stays off inside the policy.
    config.decider.kind = DeciderKind::Off;
    let policy = build_policy(EnginePolicy::Growing, &planner, &config).unwrap();
    assert_eq!(policy.name(), "growing");
    // The option off: plain growing, with or without a decider.
    config.engine.valen_aim = false;
    let policy = build_policy(EnginePolicy::Growing, &planner, &config).unwrap();
    assert_eq!(policy.name(), "growing");
    config.decider.kind = DeciderKind::Valen;
    let policy = build_policy(EnginePolicy::Growing, &planner, &config).unwrap();
    assert_eq!(policy.name(), "growing");
}

#[test]
fn the_one_step_typing_option_wires_into_the_direct_and_growing_prompts() {
    let planner: Arc<dyn ChatModel> = Arc::new(ChatClient::new(&PlannerConfig::default()).unwrap());
    let mut config = Config::default();
    // The option off: both policies keep the base instructions.
    let built = build_policy(EnginePolicy::Direct, &planner, &config).unwrap();
    assert_eq!(built.system_prompt(), core_engine::direct::SYSTEM_PROMPT);
    let built = build_policy(EnginePolicy::Growing, &planner, &config).unwrap();
    assert_eq!(built.system_prompt(), core_engine::direct::SYSTEM_PROMPT);
    // The option on: both policies carry the sentence at the end of the
    // "type" line.
    config.engine.one_step_typing = true;
    let built = build_policy(EnginePolicy::Direct, &planner, &config).unwrap();
    assert_eq!(
        built.system_prompt(),
        core_engine::direct::system_prompt(false, true)
    );
    let built = build_policy(EnginePolicy::Growing, &planner, &config).unwrap();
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
}

/// Builds each `ModelError` variant, formats it the way the engine does
/// ("model failed after one retry: {error}"), and checks the class.
#[test]
fn each_model_error_variant_classes_correctly() {
    let cases = [
        // Transport covers connection errors and timeouts: infrastructure.
        (
            ModelError::Transport("connection refused".into()),
            FailureClass::Infra,
        ),
        (
            ModelError::Transport("operation timed out".into()),
            FailureClass::Infra,
        ),
        // HTTP statuses, including rate limits: infrastructure.
        (
            ModelError::Status {
                status: 429,
                body: "slow down".into(),
            },
            FailureClass::Infra,
        ),
        (
            ModelError::Status {
                status: 503,
                body: "unavailable".into(),
            },
            FailureClass::Infra,
        ),
        // A model that answers with unusable output twice is the agent's fault.
        (
            ModelError::BadResponse("not JSON".into()),
            FailureClass::Agent,
        ),
        (
            ModelError::Unsupported("no bbox here".into()),
            FailureClass::Agent,
        ),
    ];
    for (error, expected) in cases {
        let reason = format!("model failed after one retry: {error}");
        assert_eq!(classify_reason(&reason), expected, "{reason}");
    }
}

#[test]
fn engine_and_desktop_failures_class_correctly() {
    // The engine's own budget and progress failures are the agent's.
    assert_eq!(
        classify_reason("maximum ticks reached"),
        FailureClass::Agent
    );
    assert_eq!(
        classify_reason("three no-progress escalations in a row"),
        FailureClass::Agent
    );
    // Desktop I/O problems are the environment's.
    assert_eq!(
        classify_reason("screen capture failed: no shm"),
        FailureClass::Infra
    );
    assert_eq!(
        classify_reason("desktop action failed: XTEST gone"),
        FailureClass::Infra
    );
}

#[test]
fn the_policy_flag_overrides_the_config() {
    // No flag: the config decides.
    assert_eq!(
        selected_policy(None, EnginePolicy::Direct).unwrap(),
        EnginePolicy::Direct
    );
    assert_eq!(
        selected_policy(None, EnginePolicy::Split).unwrap(),
        EnginePolicy::Split
    );
    // The flag wins, in both directions.
    assert_eq!(
        selected_policy(Some("split"), EnginePolicy::Direct).unwrap(),
        EnginePolicy::Split
    );
    assert_eq!(
        selected_policy(Some("direct"), EnginePolicy::Split).unwrap(),
        EnginePolicy::Direct
    );
    assert_eq!(
        selected_policy(Some("replay"), EnginePolicy::Direct).unwrap(),
        EnginePolicy::Replay
    );
    // Anything else is a clear error naming the two valid values.
    let error = selected_policy(Some("hybrid"), EnginePolicy::Direct)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("direct") && error.contains("split"),
        "{error}"
    );
}

#[test]
fn shard_filter_parses_and_rejects_bad_values() {
    assert_eq!(shard_filter(None, None).unwrap(), None);
    assert_eq!(
        shard_filter(Some("1".into()), Some("3".into())).unwrap(),
        Some((1, 3))
    );
    assert!(shard_filter(Some("1".into()), Some("0".into())).is_err());
    assert!(shard_filter(Some("3".into()), Some("3".into())).is_err());
    assert!(shard_filter(Some("x".into()), Some("3".into())).is_err());
    assert!(shard_filter(Some("1".into()), None).is_err());
    assert!(shard_filter(None, Some("3".into())).is_err());
}

#[test]
fn units_are_split_by_modulo() {
    assert!(unit_in_shard(0, None) && unit_in_shard(7, None));
    // Units 1 and 4 belong to shard 1 of 3; units 0, 3 to shard 0.
    assert!(unit_in_shard(1, Some((1, 3))) && unit_in_shard(4, Some((1, 3))));
    assert!(!unit_in_shard(0, Some((1, 3))) && !unit_in_shard(2, Some((1, 3))));
    assert!(unit_in_shard(2, Some((2, 3))));
}

#[test]
fn counts_escalations_by_reason_in_the_trace_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("trace.jsonl"),
        concat!(
            "{\"event\":\"run_started\",\"goal\":\"g\",\"policy\":\"split\"}\n",
            "{\"event\":\"escalation\",\"tick\":1,\"reason\":\"decider_error\"}\n",
            "{\"event\":\"escalation\",\"tick\":2,\"reason\":\"risky_follow_up\"}\n",
            "{\"event\":\"planner_response\",\"tick\":3,\"latency_ms\":10}\n",
            "{\"event\":\"escalation\",\"tick\":4,\"reason\":\"decider_error\"}\n",
        ),
    )
    .unwrap();
    assert_eq!(count_escalations(dir.path(), "decider_error"), 2);
    assert_eq!(count_escalations(dir.path(), "risky_follow_up"), 1);
    assert_eq!(count_escalations(dir.path(), "user_correction"), 0);

    // A run with no trace file, or a broken line, counts as zero rather
    // than failing the run.
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(count_escalations(empty.path(), "decider_error"), 0);
    fs::write(dir.path().join("trace.jsonl"), "not json\n").unwrap();
    assert_eq!(count_escalations(dir.path(), "decider_error"), 0);
}

fn action_exec(tick: u32) -> SessionEvent {
    SessionEvent::Trace {
        event: TraceEvent::ActionExec {
            tick,
            action: Action::Wait { ms: 100 },
            target: "something".into(),
            took_ms: 1,
        },
    }
}

fn planner_response(tick: u32) -> SessionEvent {
    SessionEvent::Trace {
        event: TraceEvent::PlannerResponse {
            tick,
            text: "{}".into(),
            latency_ms: 1,
            usage: Usage::default(),
            action_ready_ms: None,
            waited_ms: None,
        },
    }
}

fn plan(interrupts: &[(u32, &str)]) -> UserPlan {
    UserPlan {
        approved: false,
        interrupts: interrupts
            .iter()
            .map(|(tick, text)| (*tick, (*text).to_owned()))
            .collect(),
    }
}

/// Ends the simulated session and returns how many corrections were left over.
async fn finish(
    events: &broadcast::Sender<SessionEvent>,
    handle: tokio::task::JoinHandle<u32>,
) -> u32 {
    events
        .send(SessionEvent::Status {
            status: SessionStatus::Done {
                message: "done".into(),
            },
        })
        .unwrap();
    handle.await.unwrap()
}

/// Feeds one event order to the simulated user and returns the number of
/// finished actions at the moment the correction arrived.
async fn actions_before_correction(order: &[SessionEvent]) -> usize {
    let (events, events_rx) = broadcast::channel(16);
    let (commands_tx, mut commands_rx) = mpsc::channel(16);
    let handle = tokio::spawn(play_user(
        plan(&[(2, "send it to Alex")]),
        events_rx,
        commands_tx,
    ));
    let mut actions = 0;
    let mut arrived = None;
    for event in order {
        if matches!(
            event,
            SessionEvent::Trace {
                event: TraceEvent::ActionExec { .. }
            }
        ) {
            actions += 1;
        }
        events.send(event.clone()).unwrap();
        // Let the simulated user read this event before the next one.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        if arrived.is_none() && commands_rx.try_recv().is_ok() {
            arrived = Some(actions);
        }
    }
    assert_eq!(finish(&events, handle).await, 0);
    arrived.unwrap()
}

#[tokio::test]
async fn a_correction_arrives_after_the_same_action_for_every_policy() {
    // One model call per step: the response comes before its action.
    let direct = [
        planner_response(0),
        action_exec(0),
        planner_response(1),
        action_exec(1),
        planner_response(2),
        action_exec(2),
    ];
    // Chains act while the response is still arriving.
    let chain = [
        action_exec(0),
        planner_response(0),
        action_exec(1),
        planner_response(1),
        action_exec(2),
        planner_response(2),
    ];
    assert_eq!(actions_before_correction(&direct).await, 2);
    assert_eq!(actions_before_correction(&chain).await, 2);
}

#[tokio::test]
async fn corrections_that_are_due_together_arrive_oldest_first() {
    let (events, events_rx) = broadcast::channel(16);
    let (commands_tx, mut commands_rx) = mpsc::channel(16);
    let handle = tokio::spawn(play_user(
        plan(&[(0, "first"), (1, "second")]),
        events_rx,
        commands_tx,
    ));
    events.send(action_exec(0)).unwrap();
    for expected in ["first", "second"] {
        match commands_rx.recv().await {
            Some(SessionCommand::Correct { text }) => assert_eq!(text, expected),
            other => panic!("expected a correction, got {other:?}"),
        }
    }
    assert_eq!(finish(&events, handle).await, 0);
}

#[tokio::test]
async fn interrupts_never_delivered_are_counted() {
    let (events, events_rx) = broadcast::channel(16);
    let (commands_tx, mut commands_rx) = mpsc::channel(16);
    let handle = tokio::spawn(play_user(plan(&[(5, "too late")]), events_rx, commands_tx));
    events.send(action_exec(0)).unwrap();
    assert_eq!(finish(&events, handle).await, 1);
    assert!(commands_rx.try_recv().is_err());
}

#[tokio::test]
async fn confirmations_follow_the_scenario_policy() {
    let (events, events_rx) = broadcast::channel(16);
    let (commands_tx, mut commands_rx) = mpsc::channel(16);
    let mut user_plan = plan(&[]);
    user_plan.approved = true;
    let handle = tokio::spawn(play_user(user_plan, events_rx, commands_tx));

    events
        .send(SessionEvent::Status {
            status: SessionStatus::AwaitingConfirmation {
                question: "Confirm?".into(),
            },
        })
        .unwrap();
    assert!(matches!(
        commands_rx.recv().await,
        Some(SessionCommand::Confirm { approved: true })
    ));
    events
        .send(SessionEvent::Status {
            status: SessionStatus::Done {
                message: "done".into(),
            },
        })
        .unwrap();
    assert_eq!(handle.await.unwrap(), 0);
}

#[test]
fn the_score_keeps_the_optional_records_out() {
    // A refused send is a real escalation and counts.
    assert!(counts_towards_score("bare_recipient"));
    // The aim, recipe hint, done-check and recipient look records each
    // trace one question about a screen or an answer; none of them is an
    // escalation to the planner, so the score keeps them out.
    assert!(!counts_towards_score("aim_moved (12)"));
    assert!(!counts_towards_score("aim_kept (decider_error)"));
    assert!(!counts_towards_score("recipe_hint (3 steps)"));
    assert!(!counts_towards_score("done_checked (confirmed)"));
    assert!(!counts_towards_score("recipient_look (list)"));
    assert!(!counts_towards_score("recipient_look (no list)"));
    assert!(!counts_towards_score("recipient_look (error)"));
}

#[test]
fn the_recipient_look_gets_a_decider_only_with_the_check_and_one() {
    let planner: Arc<dyn ChatModel> = Arc::new(ChatClient::new(&PlannerConfig::default()).unwrap());
    // The check off: no decider, however the [decider] section reads.
    let mut config = Config::default();
    config.decider.kind = DeciderKind::Valen;
    assert!(
        recipient_look_decider(&config, Arc::clone(&planner))
            .unwrap()
            .is_none()
    );
    // The check on without a decider: still none.
    config.engine.check_recipient = true;
    config.decider.kind = DeciderKind::Off;
    assert!(
        recipient_look_decider(&config, Arc::clone(&planner))
            .unwrap()
            .is_none()
    );
    // The check on with a decider: the engine gets one.
    config.decider.kind = DeciderKind::Valen;
    assert!(recipient_look_decider(&config, planner).unwrap().is_some());
}
