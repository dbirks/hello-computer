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
    UserUpdate {
        text: String,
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
    },
    /// What the model says is still left of the goal at this turn, in its
    /// own words: the parts that are not done yet. The engine records it
    /// for every answer that has something to say, so a run can be reviewed
    /// turn by turn without reading the planner's whole answer again.
    GoalLeft {
        tick: u32,
        left: String,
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
    fn goal_left_round_trips_through_one_line() {
        let event = TraceEvent::GoalLeft {
            tick: 3,
            left: "send the report".into(),
        };
        let line = serde_json::to_string(&event).unwrap();
        assert_eq!(
            line,
            r#"{"event":"goal_left","tick":3,"left":"send the report"}"#
        );
        let back: TraceEvent = serde_json::from_str(&line).unwrap();
        assert!(matches!(
            back,
            TraceEvent::GoalLeft { tick: 3, left } if left == "send the report"
        ));
    }
}
