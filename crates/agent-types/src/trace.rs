//! What gets written down during a run.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    chat::Usage,
    decision::Answer,
    desktop::{Frame, KeyCombo, MouseButton, TakeoverEvent},
    geometry::{NormBox, NormPoint},
    voice::VoiceIntent,
};

/// Something the agent does to the desktop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Click {
        at: NormPoint,
        button: MouseButton,
        count: u8,
    },
    Hover {
        at: NormPoint,
    },
    Type {
        text: String,
    },
    /// Clicks `at`, optionally selects the old text first (`replace`), types
    /// `text`, and optionally presses Enter (`submit`). The engine runs it as
    /// smaller steps through the backend calls.
    Fill {
        at: NormPoint,
        text: String,
        replace: bool,
        submit: bool,
    },
    Press {
        combo: KeyCombo,
    },
    /// Wheel notches. Positive `dy` scrolls down.
    Scroll {
        at: NormPoint,
        dx: i32,
        dy: i32,
    },
    Wait {
        ms: u64,
    },
}

/// One line of `trace.jsonl`. The recorder adds the time.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum TraceEvent {
    RunStarted {
        goal: String,
        policy: String,
    },
    VoiceEvent {
        intent: VoiceIntent,
    },
    /// Words the user said, e.g. a mid-run correction.
    UserUpdate {
        text: String,
    },
    /// Words the service or engine says about the run itself, e.g. that it
    /// is waiting for the desktop. Kept apart from [`TraceEvent::UserUpdate`]
    /// so a client never shows it as the user's own words.
    Notice {
        text: String,
    },
    /// The planner's restatement of the goal after a user correction: the
    /// full goal as it stands now, kept in the prompt until the next
    /// correction. One event per successful restatement.
    GoalRestated {
        tick: u32,
        goal: String,
        latency_ms: u64,
    },
    PlannerRequest {
        tick: u32,
        effort: String,
        /// Everything sent except images.
        prompt: String,
    },
    PlannerResponse {
        tick: u32,
        text: String,
        latency_ms: u64,
        usage: Usage,
        /// Time from the planner request until the first action was ready to
        /// run, in milliseconds. Only set when the run acted on the first
        /// action before the rest of the plan arrived; skipped when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action_ready_ms: Option<u64>,
        /// Time from the end of the action until this answer became the
        /// run's decision, in milliseconds, for a head-start call that was
        /// kept. `latency_ms` counts from the request; this is the part of
        /// it the user really waited, because the settle loop ran under it.
        /// Skipped when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waited_ms: Option<u64>,
    },
    DeciderTick {
        tick: u32,
        answers: BTreeMap<String, Answer>,
        latency_ms: u64,
        usage: Usage,
    },
    ActionExec {
        tick: u32,
        action: Action,
        /// What the agent meant to act on, in words.
        target: String,
        took_ms: u64,
    },
    ScreenDiff {
        tick: u32,
        /// Fraction of the screen that changed, from 0 to 1.
        changed: f64,
    },
    Escalation {
        tick: u32,
        reason: String,
    },
    Ledger {
        tick: u32,
        line: String,
    },
    Compaction {
        before_tokens: u32,
        after_tokens: u32,
    },
    Confirmation {
        tick: u32,
        question: String,
        approved: bool,
    },
    Takeover {
        kind: TakeoverEvent,
    },
    OracleResult {
        passed: bool,
        detail: String,
    },
    RunFinished {
        outcome: String,
        message: String,
    },
    Error {
        message: String,
    },
}

/// What to draw on a saved screenshot.
#[derive(Debug, Clone, Default)]
pub struct Annotation {
    pub banner: String,
    pub bbox: Option<NormBox>,
    pub point: Option<NormPoint>,
}

/// Totals for one run, written to `summary.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunSummary {
    pub goal: String,
    pub outcome: String,
    /// `None` when nothing checked the result independently.
    pub passed: Option<bool>,
    pub duration_ms: u64,
    pub ticks: u32,
    pub planner_calls: u32,
    pub decider_calls: u32,
    pub planner_p50_ms: u64,
    pub planner_p95_ms: u64,
    pub decider_p50_ms: u64,
    pub decider_p95_ms: u64,
    pub escalations: BTreeMap<String, u32>,
    pub repeated_mistakes: u32,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub completion_tokens: u64,
    pub system_prompt_tokens: u32,
    pub max_ledger_tokens: u32,
}

/// Records a run. Must never fail the run: problems are logged and swallowed.
pub trait Recorder: Send + Sync {
    fn record(&self, event: &TraceEvent);
    /// Saves the raw screenshot, plus an annotated copy when `note` is given.
    fn frame(&self, tick: u32, frame: &Frame, note: Option<&Annotation>);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_round_trips_through_json() {
        let event = TraceEvent::Notice {
            text: "connecting to the desktop".into(),
        };
        let line = serde_json::to_string(&event).unwrap();
        assert!(line.contains("\"event\":\"notice\""), "{line}");
        let back: TraceEvent = serde_json::from_str(&line).unwrap();
        match back {
            TraceEvent::Notice { text } => {
                assert_eq!(text, "connecting to the desktop");
            }
            other => panic!("wrong event came back: {other:?}"),
        }
    }

    #[test]
    fn goal_restated_round_trips_through_json() {
        let event = TraceEvent::GoalRestated {
            tick: 3,
            goal: "Finish the task and keep the result.".into(),
            latency_ms: 42,
        };
        let line = serde_json::to_string(&event).unwrap();
        assert!(line.contains("\"event\":\"goal_restated\""), "{line}");
        let back: TraceEvent = serde_json::from_str(&line).unwrap();
        match back {
            TraceEvent::GoalRestated {
                tick,
                goal,
                latency_ms,
            } => {
                assert_eq!(tick, 3);
                assert_eq!(goal, "Finish the task and keep the result.");
                assert_eq!(latency_ms, 42);
            }
            other => panic!("wrong event came back: {other:?}"),
        }
    }
}
