//! The state one run carries between turns: the ledger, the text typed and
//! received, counters and history, plus `RunIo`, the hub every part writes
//! through. The loop file keeps only the turn; these shared types and the
//! small status helpers live here so every module reaches for the same names.

use std::{sync::Arc, time::Duration};

use agent_types::{
    Action, Annotation, Effort, Frame, NormPoint, Recorder, SessionEvent, SessionStatus,
    TraceEvent, WindowInfo, config::EngineConfig,
};
use tokio::sync::broadcast;

use super::action::same_action;
use crate::recipient::RecipientGuard;
use crate::{
    ledger::Ledger,
    policy::{LastAction, Step},
};

#[derive(Clone)]
pub(super) struct EventRecorder {
    pub(super) recorder: Arc<dyn Recorder>,
    pub(super) events: broadcast::Sender<SessionEvent>,
}

impl Recorder for EventRecorder {
    fn record(&self, event: &TraceEvent) {
        self.recorder.record(event);
        let _ = self.events.send(SessionEvent::Trace {
            event: event.clone(),
        });
    }

    fn frame(&self, tick: u32, frame: &Frame, note: Option<&Annotation>) {
        self.recorder.frame(tick, frame, note);
    }
}

pub(super) struct RunIo<'a> {
    pub(super) events: &'a broadcast::Sender<SessionEvent>,
    recorder: Arc<dyn Recorder>,
    status: SessionStatus,
}

impl<'a> RunIo<'a> {
    pub(super) fn new(
        events: &'a broadcast::Sender<SessionEvent>,
        recorder: Arc<dyn Recorder>,
    ) -> Self {
        Self {
            events,
            recorder,
            status: SessionStatus::Idle,
        }
    }

    pub(super) fn trace(&self, event: TraceEvent) {
        self.recorder.record(&event);
        let _ = self.events.send(SessionEvent::Trace { event });
    }

    pub(super) fn status(&mut self, status: SessionStatus) {
        if self.status == status {
            return;
        }
        self.status = status.clone();
        let _ = self.events.send(SessionEvent::Status { status });
    }
}

pub(super) fn record_frame(
    io: &RunIo<'_>,
    tick: u32,
    frame: &Frame,
    banner: String,
    point: Option<NormPoint>,
) {
    io.recorder.frame(
        tick,
        frame,
        Some(&Annotation {
            banner,
            bbox: None,
            point,
        }),
    );
}

pub(super) struct StepInput<'a> {
    pub(super) goal: &'a str,
    pub(super) frame: &'a Frame,
    pub(super) window: Option<&'a WindowInfo>,
}

pub(super) struct RunState {
    pub(super) ledger: Ledger,
    /// The text typed in this run, for the confirmation to check against
    /// the user's words.
    pub(super) typed_text: Vec<String>,
    /// The user's own words during the run: corrections and answers.
    /// Kept apart from the ledger so a compaction cannot lose them.
    pub(super) user_text: Vec<String>,
    pub(super) tick: u32,
    pub(super) last: Option<LastAction>,
    /// The effort the next planner request uses: the run's normal effort
    /// from the config, raised to High for one step after an escalation.
    pub(super) effort: Effort,
    pub(super) no_progress: u32,
    pub(super) escalations: u32,
    pub(super) last_note: Option<String>,
    pub(super) previous_mistake: Option<Mistake>,
    pub(super) refusals: Vec<Refusal>,
    pub(super) last_stale_target: Option<String>,
    /// The target of the most recent look-again skip, and how many stale
    /// screens it has had in a row. After two for one target the engine
    /// acts anyway, so a page that keeps moving cannot block the run.
    pub(super) look_again_target: Option<String>,
    pub(super) look_again_streak: u32,
    /// Turns in a row that ended with two unreadable model answers. One
    /// readable answer resets it; `BAD_TURN_LIMIT` of them end the run
    /// (see decide.rs).
    pub(super) bad_turns: u32,
    pub(super) revision: u64,
    pub(super) paused: bool,
    pub(super) commands_open: bool,
    pub(super) takeover_open: bool,
    pub(super) deadline: tokio::time::Instant,
    /// Whether the bare-recipient check runs this run.
    pub(super) check_recipient: bool,
    /// The bare-recipient check, fed every action that really ran.
    pub(super) recipient: RecipientGuard,
}

impl RunState {
    pub(super) fn new(config: &EngineConfig) -> Self {
        let now = tokio::time::Instant::now();
        let deadline = now
            .checked_add(Duration::from_secs(config.max_run_secs))
            .unwrap_or(now);
        Self {
            ledger: Ledger::new(),
            typed_text: Vec::new(),
            user_text: Vec::new(),
            tick: 0,
            last: None,
            // The run starts at the config's normal effort; an escalation
            // raises it for one step and the decide step brings it back.
            effort: config.effort,
            no_progress: 0,
            escalations: 0,
            last_note: None,
            previous_mistake: None,
            refusals: Vec::new(),
            last_stale_target: None,
            look_again_target: None,
            look_again_streak: 0,
            bad_turns: 0,
            revision: 0,
            paused: false,
            commands_open: true,
            takeover_open: true,
            deadline,
            check_recipient: config.check_recipient,
            recipient: RecipientGuard::default(),
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Mistake {
    pub(super) action: Action,
}

pub(super) struct Refusal {
    pub(super) action: Action,
    pub(super) target: String,
}

impl Refusal {
    pub(super) fn matches(&self, action: &Action, target: &str) -> bool {
        same_action(&self.action, action) && self.target == target
    }
}

pub(super) enum PolicyOutcome {
    Step(Step),
    Paused,
    Cancelled,
    Failed(String),
    /// The model answered twice with unreadable responses in one turn:
    /// decide.rs wrote the ledger line and counted the turn, and the
    /// loop starts the next turn with a fresh picture.
    NoAction,
}

#[derive(PartialEq, Eq)]
pub(super) enum CommandEffect {
    Continue,
    Corrected,
    Paused,
    Resumed,
    Cancelled,
}

pub(super) fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

pub(super) fn failed(io: &RunIo<'_>, reason: String) -> SessionStatus {
    io.trace(TraceEvent::Error {
        message: reason.clone(),
    });
    SessionStatus::Failed { reason }
}

pub(super) fn outcome_name(status: &SessionStatus) -> &'static str {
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

pub(super) fn status_message(status: &SessionStatus) -> String {
    match status {
        SessionStatus::Done { message } => message.clone(),
        SessionStatus::NeedsUser { question } => question.clone(),
        SessionStatus::Failed { reason } => reason.clone(),
        SessionStatus::Cancelled => "cancelled".into(),
        SessionStatus::Idle
        | SessionStatus::Running
        | SessionStatus::Paused
        | SessionStatus::AwaitingConfirmation { .. } => String::new(),
    }
}
