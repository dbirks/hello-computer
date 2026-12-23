//! Model health for benchmark runs: an up-front decider probe and a breaker
//! that pauses the run when infrastructure errors pile up.

use std::{fmt::Debug, future::Future, pin::Pin, sync::Arc, time::Duration};

use agent_types::config::Config;
use anyhow::{Result, bail};
use model_clients::probe::{ProbeResult, probe};

/// When to pause a run, how long each pause is, and when to give up. The
/// times are plain fields so tests can inject short ones.
#[derive(Debug, Clone)]
pub struct HealthGate {
    /// Consecutive infrastructure results that trigger a health check.
    pub trigger: usize,
    /// How long to wait before each health check.
    pub wait: Duration,
    /// Failed health checks tolerated before the run gives up.
    pub max_waits: u32,
}

impl Default for HealthGate {
    fn default() -> Self {
        Self {
            trigger: 3,
            wait: Duration::from_secs(60),
            max_waits: 10,
        }
    }
}

/// The outcome of one health check. The detail names the failing check; it
/// never carries keys or URLs, because the model clients redact those.
#[derive(Debug)]
pub struct HealthOutcome {
    pub healthy: bool,
    pub detail: String,
}

/// A model health check. Production uses [`ModelHealth`]; tests inject their
/// own so the breaker logic runs without a network.
pub trait HealthChecker: Send + Sync + Debug {
    fn check(&self) -> Pin<Box<dyn Future<Output = HealthOutcome> + Send + '_>>;
}

/// Checks the live planner, and the decider on split runs, through the
/// model-clients probe: the planner rows always, the decider rows only when
/// the policy actually uses a decider. Voice never gates a bench run.
#[derive(Debug)]
pub struct ModelHealth {
    pub config: Config,
    pub split: bool,
}

impl HealthChecker for ModelHealth {
    fn check(&self) -> Pin<Box<dyn Future<Output = HealthOutcome> + Send + '_>> {
        Box::pin(async move {
            let results = probe(&self.config).await;
            let judged = relevant_rows(&results, self.split);
            let failed: Vec<String> = judged
                .iter()
                .filter(|result| !result.ok)
                .map(|result| format!("{}: {}", result.name, result.detail))
                .collect();
            if failed.is_empty() {
                return HealthOutcome {
                    healthy: true,
                    detail: "every checked model answered".into(),
                };
            }
            HealthOutcome {
                healthy: false,
                detail: failed.join("; "),
            }
        })
    }
}

/// The probe rows a health check judges: planner rows always, decider rows
/// (chat or valen) only on split runs.
fn relevant_rows(results: &[ProbeResult], split: bool) -> Vec<&ProbeResult> {
    results
        .iter()
        .filter(|result| {
            if result.name.starts_with("planner") {
                true
            } else {
                split && is_decider_row(&result.name)
            }
        })
        .collect()
}

/// True for the probe rows that check the decision model.
fn is_decider_row(name: &str) -> bool {
    name.starts_with("decider") || name.starts_with("valen")
}

/// The failed decider probe rows, formatted for a clear stop message.
fn decider_failures(results: &[ProbeResult]) -> Vec<String> {
    results
        .iter()
        .filter(|result| is_decider_row(&result.name) && !result.ok)
        .map(|result| format!("{}: {}", result.name, result.detail))
        .collect()
}

/// Asks the decision model one small question before any split run starts.
/// A decider that is down must stop the run up front, not fail per scenario.
/// The probe details are safe to print: the model clients redact keys and
/// URLs out of their errors.
///
/// # Errors
/// Fails when a decider probe row failed; the message names the failed rows.
pub async fn ensure_decider(config: &Config) -> Result<()> {
    let results = probe(config).await;
    let failures = decider_failures(&results);
    if failures.is_empty() {
        return Ok(());
    }
    bail!(
        "the decision model failed its probe before any scenario ran ({}); \
         fix the decider and run again",
        failures.join("; ")
    )
}

/// Pauses the run when infrastructure errors pile up: after `trigger`
/// consecutive infrastructure results it waits, checks the models, and only
/// goes on once they answer. Gives up after `max_waits` failed checks.
#[derive(Debug)]
pub struct InfraBreaker {
    gate: HealthGate,
    checker: Arc<dyn HealthChecker>,
    consecutive: usize,
    waits: u32,
}

impl InfraBreaker {
    #[must_use]
    pub fn new(gate: HealthGate, checker: Arc<dyn HealthChecker>) -> Self {
        Self {
            gate,
            checker,
            consecutive: 0,
            waits: 0,
        }
    }

    /// How many health-check waits the breaker has used since it last went
    /// on. Tests read this to check the give-up limit.
    #[cfg(test)]
    #[must_use]
    pub fn waits(&self) -> u32 {
        self.waits
    }

    /// Records one finished unit. `Ok(())` means the run may go on; the
    /// `Err` is the clear give-up message.
    ///
    /// # Errors
    /// Fails once `max_waits` health checks in a row have failed.
    pub async fn after_unit(&mut self, infra: bool) -> Result<()> {
        if !infra {
            self.consecutive = 0;
            return Ok(());
        }
        self.consecutive += 1;
        if self.consecutive < self.gate.trigger {
            return Ok(());
        }
        loop {
            tokio::time::sleep(self.gate.wait).await;
            let outcome = self.checker.check().await;
            if outcome.healthy {
                // The models answer again: start the streak and the wait
                // count fresh.
                self.consecutive = 0;
                self.waits = 0;
                return Ok(());
            }
            self.waits += 1;
            tracing::warn!(
                "health check failed ({}); waiting {}s before checking again",
                outcome.detail,
                self.gate.wait.as_secs()
            );
            if self.waits >= self.gate.max_waits {
                bail!(
                    "the models still do not answer after {} health-check \
                     waits of {}s each; giving up on this run",
                    self.waits,
                    self.gate.wait.as_secs()
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;
