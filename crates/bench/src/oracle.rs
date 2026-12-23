//! Evaluates one scenario's checks against the app's current state in the
//! sandbox, without running the engine. Used by `evals/solvability` to prove
//! that a solution left the mock in a passing state.

use std::path::Path;

use anyhow::{Context, Result};

use crate::{ops, sandbox::Sandbox, scenario::Scenario};

/// Reads the scenario `id` from `scenarios_dir`, checks the app's current
/// state in the sandbox against its checks, prints one line per failed check
/// and returns whether everything passed.
pub async fn run(id: &str, scenarios_dir: &Path) -> Result<bool> {
    let scenario = find_scenario(id, scenarios_dir)?;
    let sandbox = Sandbox::localhost()?;
    check(&sandbox, &scenario).await
}

/// Loads `scenarios_dir` and picks out the scenario with this id.
pub fn find_scenario(id: &str, scenarios_dir: &Path) -> Result<Scenario> {
    let scenarios = crate::scenario::load_scenarios(scenarios_dir)?;
    scenarios
        .iter()
        .find(|candidate| candidate.id == id)
        .cloned()
        .with_context(|| {
            format!(
                "no scenario with id {id:?} below {}",
                scenarios_dir.display()
            )
        })
}

/// Reads the app's state from the sandbox and reports every check outcome.
pub async fn check(sandbox: &Sandbox, scenario: &Scenario) -> Result<bool> {
    let state = sandbox.state(&scenario.app).await?;
    let (passed, failures) = ops::evaluate_all(&state, &scenario.checks);
    for failure in &failures {
        println!("FAIL {failure}");
    }
    if passed {
        println!(
            "OK {}: all {} checks pass",
            scenario.id,
            scenario.checks.len()
        );
    } else {
        println!(
            "FAILED {}: {} of {} checks failed",
            scenario.id,
            failures.len(),
            scenario.checks.len()
        );
    }
    Ok(passed)
}

#[cfg(test)]
mod tests;
