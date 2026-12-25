// Integration test for the `bench recipe` writer. The recipe module is
// pulled in by path because the bench crate is a binary.
// Test assertions use unwrap to stay readable.
#![allow(clippy::unwrap_used)]

#[path = "../src/recipe.rs"]
mod recipe;

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{fs, path::Path};

use agent_types::{Action, MouseButton, NormPoint, TraceEvent};

/// A trace of a run that passed with one click step.
fn passing_trace(dir: &Path) -> std::path::PathBuf {
    let events = [
        TraceEvent::RunStarted {
            goal: "Say hello".into(),
            policy: "direct".into(),
        },
        TraceEvent::OracleResult {
            passed: true,
            detail: "ok".into(),
        },
        TraceEvent::ActionExec {
            tick: 0,
            action: Action::Click {
                at: NormPoint::new(0.1, 0.2),
                button: MouseButton::Left,
                count: 1,
            },
            target: "Hello button".into(),
            took_ms: 1,
        },
        TraceEvent::ScreenDiff {
            tick: 0,
            changed: 0.2,
        },
        TraceEvent::RunFinished {
            outcome: "done".into(),
            message: "done".into(),
        },
    ];
    let text = events
        .iter()
        .map(|event| serde_json::to_string(event).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let path = dir.join("trace.jsonl");
    fs::write(&path, text).unwrap();
    path
}

#[test]
fn the_recipe_is_private_and_may_replace_an_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let trace = passing_trace(dir.path());
    let out = dir.path().join("recipes").join("say-hello.json");
    recipe::command(&trace, &out).unwrap();
    // Mode 0600: readable only by its owner, like the command line.
    #[cfg(unix)]
    {
        let mode = fs::metadata(&out).unwrap().mode();
        assert_eq!(mode & 0o777, 0o600, "the recipe must be mode 0600");
    }
    // bench may overwrite today: a second write replaces the old file
    // instead of refusing it.
    recipe::command(&trace, &out).unwrap();
    #[cfg(unix)]
    {
        let mode = fs::metadata(&out).unwrap().mode();
        assert_eq!(mode & 0o777, 0o600, "the rewritten recipe must stay 0600");
    }
}
