use std::collections::BTreeSet;

use agent_types::{RunSummary, TraceEvent, Usage};

/// Running totals updated as trace events arrive. The trace file is never
/// read to produce a summary.
pub(crate) struct SummaryState {
    pub summary: RunSummary,
    planner_latencies: Vec<u64>,
    decider_latencies: Vec<u64>,
    ticks: BTreeSet<u32>,
    ledger_characters: u64,
    ledger_base_tokens: u32,
}

impl SummaryState {
    pub fn new(goal: &str) -> Self {
        Self {
            summary: RunSummary {
                goal: goal.to_owned(),
                ..RunSummary::default()
            },
            planner_latencies: Vec::new(),
            decider_latencies: Vec::new(),
            ticks: BTreeSet::new(),
            ledger_characters: 0,
            ledger_base_tokens: 0,
        }
    }

    pub fn observe(&mut self, event: &TraceEvent) {
        match event {
            TraceEvent::PlannerRequest { tick, .. }
            | TraceEvent::GoalRestated { tick, .. }
            | TraceEvent::ScreenDiff { tick, .. }
            | TraceEvent::Confirmation { tick, .. } => {
                self.ticks.insert(*tick);
            }
            TraceEvent::PlannerResponse {
                tick,
                latency_ms,
                usage,
                ..
            } => {
                self.ticks.insert(*tick);
                self.summary.planner_calls = self.summary.planner_calls.saturating_add(1);
                self.planner_latencies.push(*latency_ms);
                Self::add_usage(&mut self.summary, usage);
            }
            TraceEvent::DeciderTick {
                tick,
                latency_ms,
                usage,
                ..
            } => {
                self.ticks.insert(*tick);
                self.summary.decider_calls = self.summary.decider_calls.saturating_add(1);
                self.decider_latencies.push(*latency_ms);
                Self::add_usage(&mut self.summary, usage);
            }
            TraceEvent::ActionExec { tick, .. } => {
                self.ticks.insert(*tick);
            }
            TraceEvent::Escalation { tick, reason } => {
                self.ticks.insert(*tick);
                let count = self.summary.escalations.entry(reason.clone()).or_default();
                *count = count.saturating_add(1);
            }
            TraceEvent::Ledger { tick, line } => {
                self.ticks.insert(*tick);
                if line.starts_with("MISTAKE") {
                    self.summary.repeated_mistakes =
                        self.summary.repeated_mistakes.saturating_add(1);
                }
                let characters = u64::try_from(line.chars().count()).unwrap_or(u64::MAX);
                self.ledger_characters = self.ledger_characters.saturating_add(characters);
                self.update_ledger_peak();
            }
            TraceEvent::Compaction {
                before_tokens,
                after_tokens,
            } => {
                self.summary.max_ledger_tokens = self.summary.max_ledger_tokens.max(*before_tokens);
                self.ledger_base_tokens = *after_tokens;
                self.ledger_characters = 0;
                self.update_ledger_peak();
            }
            TraceEvent::OracleResult { passed, .. } => {
                self.summary.passed = Some(*passed);
            }
            TraceEvent::RunFinished { outcome, .. } => {
                self.summary.outcome = outcome.clone();
            }
            TraceEvent::RunStarted { .. }
            | TraceEvent::VoiceEvent { .. }
            | TraceEvent::UserUpdate { .. }
            | TraceEvent::Notice { .. }
            | TraceEvent::Takeover { .. }
            | TraceEvent::Error { .. } => {}
        }
        self.summary.ticks = u32::try_from(self.ticks.len()).unwrap_or(u32::MAX);
    }

    fn add_usage(summary: &mut RunSummary, usage: &Usage) {
        summary.prompt_tokens = summary
            .prompt_tokens
            .saturating_add(u64::from(usage.prompt_tokens));
        summary.cached_tokens = summary
            .cached_tokens
            .saturating_add(u64::from(usage.cached_tokens));
        summary.completion_tokens = summary
            .completion_tokens
            .saturating_add(u64::from(usage.completion_tokens));
    }

    fn update_ledger_peak(&mut self) {
        let added = u32::try_from(self.ledger_characters / 4).unwrap_or(u32::MAX);
        let current = self.ledger_base_tokens.saturating_add(added);
        self.summary.max_ledger_tokens = self.summary.max_ledger_tokens.max(current);
    }

    pub fn finish(&mut self, passed: Option<bool>, duration_ms: u64) -> RunSummary {
        if passed.is_some() {
            self.summary.passed = passed;
        }
        if self.summary.outcome.is_empty() {
            self.summary.outcome = match self.summary.passed {
                Some(true) => "passed",
                Some(false) => "failed",
                None => "unknown",
            }
            .to_owned();
        }
        self.summary.duration_ms = duration_ms;
        self.planner_latencies.sort_unstable();
        self.decider_latencies.sort_unstable();
        self.summary.planner_p50_ms = nearest_rank(&self.planner_latencies, 50);
        self.summary.planner_p95_ms = nearest_rank(&self.planner_latencies, 95);
        self.summary.decider_p50_ms = nearest_rank(&self.decider_latencies, 50);
        self.summary.decider_p95_ms = nearest_rank(&self.decider_latencies, 95);
        self.summary.clone()
    }
}

/// Nearest-rank percentile: rank = ceil(percent * N / 100), one-based.
fn nearest_rank(sorted: &[u64], percent: u64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (u128::from(percent) * sorted.len() as u128).div_ceil(100);
    let index = usize::try_from(rank.saturating_sub(1))
        .unwrap_or(usize::MAX)
        .min(sorted.len() - 1);
    sorted.get(index).copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::nearest_rank;

    #[test]
    fn percentiles_use_nearest_rank() {
        let values = [10, 20, 30, 40];
        assert_eq!(nearest_rank(&values, 50), 20);
        assert_eq!(nearest_rank(&values, 95), 40);
        assert_eq!(nearest_rank(&[], 95), 0);
    }
}
