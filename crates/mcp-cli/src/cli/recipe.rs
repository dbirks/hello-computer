//! `agent recipe RUN_DIR [--out FILE]`: save a finished run as a recipe.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::Result;
use core_engine::replay::Recipe;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

/// The one warning a recipe always carries, because it keeps every text
/// the agent typed.
pub const TYPED_TEXT_WARNING: &str = "This file contains every text the agent typed. Do not share it if that includes passwords or private data.";

/// Builds a recipe from `run_dir/trace.jsonl` and writes it as JSON. The
/// default file is `recipes/<short name from the goal>.json` under the
/// current folder; an existing file is never overwritten.
pub fn recipe(run_dir: &Path, out: Option<&Path>) -> Result<()> {
    if !run_dir.is_dir() {
        anyhow::bail!(
            "{} is not a directory. Point recipe at a run directory such as runs/20260101-120000_example, which `agent run` prints when it finishes.",
            run_dir.display()
        );
    }
    let trace_path = run_dir.join("trace.jsonl");
    let recipe = Recipe::from_finished_trace(&trace_path).map_err(|error| {
        anyhow::anyhow!(
            "could not build a recipe from {}: {error}.",
            trace_path.display()
        )
    })?;
    let json = serde_json::to_string_pretty(&recipe)
        .map_err(|error| anyhow::anyhow!("could not encode the recipe: {error}"))?;
    let out = out
        .map(Path::to_path_buf)
        .unwrap_or_else(|| default_out(&recipe.goal));
    if let Some(parent) = out.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|error| anyhow::anyhow!("could not create {}: {error}", parent.display()))?;
    }
    write_new(&out, &json)?;

    println!("goal: {}", recipe.goal);
    println!("steps: {}", recipe.steps.len());
    for (number, step) in recipe.steps.iter().enumerate() {
        let risky = if step.risky { " (risky)" } else { "" };
        println!(
            "  {}: {} \"{}\"{}",
            number + 1,
            step.action.kind,
            step.target,
            risky
        );
    }
    println!("recipe: {}", out.display());
    println!("{TYPED_TEXT_WARNING}");
    Ok(())
}

/// The default output file for a goal: `recipes/<slug>.json` under the
/// current folder. The slug keeps the name inside that folder.
fn default_out(goal: &str) -> PathBuf {
    PathBuf::from("recipes").join(format!("{}.json", goal_slug(goal)))
}

/// Writes `text` to `path`, refusing a file that already exists and keeping
/// the new file readable only by its owner on Unix.
fn write_new(path: &Path, text: &str) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    // A recipe keeps every typed text; only the owner may read it.
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            anyhow::anyhow!(
                "{} already exists; a recipe is never overwritten. Pass another file with --out.",
                path.display()
            )
        } else {
            anyhow::anyhow!("could not write {}: {error}", path.display())
        }
    })?;
    file.write_all(text.as_bytes())
        .map_err(|error| anyhow::anyhow!("could not write {}: {error}", path.display()))?;
    Ok(())
}

/// A short file name from the goal: lowercase ASCII letters, digits and
/// dashes only, so the name can never leave the `recipes` folder, whatever
/// the goal contains. Spaces, slashes, dots and non-ASCII letters all
/// become dashes.
fn goal_slug(goal: &str) -> String {
    const MAX_LEN: usize = 40;
    let mut slug = String::new();
    let mut dash = false;
    for ch in goal.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !slug.is_empty() {
            slug.push('-');
            dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.len() > MAX_LEN {
        slug.truncate(MAX_LEN);
        while slug.ends_with('-') {
            slug.pop();
        }
    }
    if slug.is_empty() {
        "recipe".into()
    } else {
        slug
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn the_slug_of_a_messy_goal_stays_inside_the_folder() {
        // Spaces, slashes, dots and non-ASCII letters all become dashes;
        // the result is never empty, never a path, and never leaves the
        // folder as `..`.
        for goal in [
            "Open the file report.txt",
            "../../etc/passwd",
            "a/b/c",
            "ünïcode göal",
            "...",
            "   ",
            "",
        ] {
            let slug = goal_slug(goal);
            assert!(
                !slug.is_empty()
                    && !slug.contains('/')
                    && !slug.contains('.')
                    && !slug.contains('\\'),
                "bad slug {slug:?} for goal {goal:?}"
            );
            assert!(!slug.contains(".."), "bad slug {slug:?} for goal {goal:?}");
            assert!(
                slug.chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-'),
                "bad slug {slug:?} for goal {goal:?}"
            );
        }
        assert_eq!(
            goal_slug("Open the file report.txt"),
            "open-the-file-report-txt"
        );
        assert_eq!(goal_slug("../../etc/passwd"), "etc-passwd");
        assert_eq!(goal_slug(""), "recipe");
    }

    /// A run directory with a trace of a done run, one click step.
    fn done_run_dir(dir: &Path) -> PathBuf {
        use agent_types::{Action, MouseButton, NormPoint, TraceEvent};
        let events = [
            TraceEvent::RunStarted {
                goal: "Say hello".into(),
                policy: "direct".into(),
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
        fs::write(dir.join("trace.jsonl"), text).unwrap();
        dir.to_path_buf()
    }

    #[test]
    fn a_written_recipe_is_private_and_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let run_dir = done_run_dir(dir.path());
        let out = dir.path().join("recipes").join("say-hello.json");
        recipe(&run_dir, Some(&out)).unwrap();
        // Mode 0600: readable only by its owner.
        let mode = fs::metadata(&out).unwrap().mode();
        assert_eq!(mode & 0o777, 0o600, "the recipe must be mode 0600");
        // The first content survives a second attempt.
        let first = fs::read_to_string(&out).unwrap();
        let error = recipe(&run_dir, Some(&out)).unwrap_err();
        assert!(
            error.to_string().contains("already exists"),
            "the second write must say the file exists: {error}"
        );
        assert_eq!(fs::read_to_string(&out).unwrap(), first);
    }

    #[test]
    fn the_default_path_stays_under_recipes() {
        // Whatever the goal says, the default file stays a plain name
        // under `recipes` of the current folder.
        assert_eq!(
            default_out("Open the file report.txt"),
            PathBuf::from("recipes/open-the-file-report-txt.json")
        );
        assert_eq!(
            default_out("../../etc/passwd"),
            PathBuf::from("recipes/etc-passwd.json")
        );
        assert_eq!(default_out(""), PathBuf::from("recipes/recipe.json"));
    }
}
