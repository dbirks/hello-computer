//! Pure state for the pill and drawer. No GTK here, so the rules about what
//! the window shows can be tested on their own.

use agent_types::session::{
    ClientMessage, ControlMessage, ServerMessage, ServiceState, SessionCommand, SessionEvent,
    SessionStatus,
};
use agent_types::trace::{Action, TraceEvent};

/// What the status dot shows. Colour is never the only signal: every state
/// also has [`UiState::dot_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dot {
    #[default]
    Idle,
    Running,
    /// Paused: amber, like waiting.
    Paused,
    /// Waiting for the user: amber.
    Waiting,
    Done,
    Failed,
    Cancelled,
}

/// One row of the drawer's step list.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub tick: u32,
    /// The action in words, e.g. "Click Compose button".
    pub text: String,
    pub took_ms: Option<u64>,
    /// The planner's `seen` sentence, shown dim under the action.
    pub seen: Option<String>,
    /// Escalations and mistakes get an amber left bar.
    pub warn: bool,
    /// Shown when the row is clicked.
    pub detail: String,
}

#[derive(Debug)]
pub struct UiState {
    pub status: SessionStatus,
    pub mic_available: bool,
    pub mic_on: bool,
    /// True while the microphone is on but the voice session has not opened
    /// yet; the button shows a connecting state and a click cancels.
    pub mic_connecting: bool,
    /// The most recent goal, needed to answer a `needs_user` as a new run.
    pub goal: Option<String>,
    pub steps: Vec<Step>,
    pub selected: Option<usize>,
    /// "Starting..." or one plain sentence with the fix, shown in the entry.
    pub notice: Option<String>,
    /// A planner `seen` waiting for its action step.
    seen_pending: Option<String>,
    last_tick: u32,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            status: SessionStatus::Idle,
            mic_available: false,
            mic_on: false,
            mic_connecting: false,
            goal: None,
            steps: Vec::new(),
            selected: None,
            notice: None,
            seen_pending: None,
            last_tick: 0,
        }
    }
}

impl UiState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// True while the engine is working on a goal and the Stop button applies.
    #[must_use]
    pub fn run_active(&self) -> bool {
        matches!(
            self.status,
            SessionStatus::Running
                | SessionStatus::Paused
                | SessionStatus::AwaitingConfirmation { .. }
        )
    }

    /// The question to show above the entry while `needs_user`.
    #[must_use]
    pub fn question(&self) -> Option<&str> {
        match &self.status {
            SessionStatus::NeedsUser { question } => Some(question),
            _ => None,
        }
    }

    #[must_use]
    pub fn confirm_question(&self) -> Option<&str> {
        match &self.status {
            SessionStatus::AwaitingConfirmation { question } => Some(question),
            _ => None,
        }
    }

    #[must_use]
    pub fn dot(&self) -> Dot {
        match &self.status {
            SessionStatus::Idle => Dot::Idle,
            SessionStatus::Running => Dot::Running,
            SessionStatus::Paused => Dot::Paused,
            SessionStatus::AwaitingConfirmation { .. } | SessionStatus::NeedsUser { .. } => {
                Dot::Waiting
            }
            SessionStatus::Done { .. } => Dot::Done,
            SessionStatus::Failed { .. } => Dot::Failed,
            SessionStatus::Cancelled => Dot::Cancelled,
        }
    }

    /// The text form of the dot's state. Never rely on colour alone.
    #[must_use]
    pub fn dot_text(&self) -> &'static str {
        match self.dot() {
            Dot::Idle => "Idle",
            Dot::Running => "Running",
            Dot::Paused => "Paused",
            Dot::Waiting => "Waiting for you",
            Dot::Done => "Done",
            Dot::Failed => "Failed",
            Dot::Cancelled => "Cancelled",
        }
    }

    /// The line at the top of the drawer: how the run ended once it is
    /// over, or the goal while it is still going. `None` when idle with no
    /// goal yet, so the drawer stays quiet instead of saying "nothing".
    #[must_use]
    pub fn summary(&self) -> Option<String> {
        match &self.status {
            SessionStatus::Running
            | SessionStatus::Paused
            | SessionStatus::AwaitingConfirmation { .. } => {
                self.goal.clone().map(|goal| format!("Goal: {goal}"))
            }
            SessionStatus::NeedsUser { question } => Some(format!("Question: {question}")),
            SessionStatus::Done { message } => Some(format!("Done: {message}")),
            SessionStatus::Failed { reason } => Some(format!("Failed: {reason}")),
            SessionStatus::Cancelled => Some("Cancelled".to_string()),
            SessionStatus::Idle => None,
        }
    }

    /// Placeholder text for the entry: it changes with the phase, and a
    /// finished run keeps its result there until the user types over it.
    #[must_use]
    pub fn entry_placeholder(&self) -> String {
        if self.run_active() {
            return "Change what I'm doing...".to_string();
        }
        match &self.status {
            SessionStatus::Done { message } => format!("Done: {message}"),
            SessionStatus::Failed { reason } => format!("Failed: {reason}"),
            SessionStatus::Cancelled => "Cancelled.".to_string(),
            _ => "What should I do?".to_string(),
        }
    }

    /// What Enter in the entry should send, if anything.
    #[must_use]
    pub fn entry_message(&self, text: &str) -> Option<ClientMessage> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        match &self.status {
            SessionStatus::NeedsUser { question } => {
                if self.run_active() {
                    Some(correct(text))
                } else {
                    // The run ended, so ask for a new one that carries the
                    // old goal, the question and the reply together.
                    let goal = match &self.goal {
                        Some(goal) => format!("{goal} (question: {question}; answer: {text})"),
                        None => text.to_string(),
                    };
                    Some(ClientMessage::Command(SessionCommand::Start { goal }))
                }
            }
            _ if self.run_active() => Some(correct(text)),
            _ => Some(ClientMessage::Command(SessionCommand::Start {
                goal: text.to_string(),
            })),
        }
    }

    /// Applies one line from the service.
    pub fn apply(&mut self, message: &ServerMessage) {
        match message {
            ServerMessage::Event(SessionEvent::Status { status }) => {
                self.status = status.clone();
                if !self.run_active() {
                    self.selected = None;
                }
            }
            ServerMessage::Event(SessionEvent::Trace { event }) => self.apply_trace(event),
            ServerMessage::State(ServiceState::Microphone {
                on,
                available,
                connecting,
            }) => {
                self.mic_on = *on;
                self.mic_available = *available;
                self.mic_connecting = *connecting;
            }
        }
    }

    fn apply_trace(&mut self, event: &TraceEvent) {
        match event {
            TraceEvent::RunStarted { goal, .. } => {
                self.goal = Some(goal.clone());
                self.steps.clear();
                self.selected = None;
                self.seen_pending = None;
                // A pre-run service notice (waiting for the desktop, say)
                // is stale once the run has started.
                self.notice = None;
            }
            TraceEvent::Notice { text } => {
                // The service's own words about the run. They go to the
                // neutral notice slot in the entry, never to the step list
                // as if the user had said them.
                self.notice = Some(text.clone());
            }
            TraceEvent::ActionExec {
                tick,
                action,
                target,
                took_ms,
            } => {
                self.last_tick = *tick;
                let text = action_words(action, target);
                let detail = action_detail(action, *took_ms, &text);
                self.steps.push(Step {
                    tick: *tick,
                    text,
                    took_ms: Some(*took_ms),
                    seen: self.seen_pending.take(),
                    warn: false,
                    detail,
                });
            }
            TraceEvent::PlannerResponse { text, .. } => {
                self.seen_pending = parse_seen(text);
            }
            TraceEvent::Escalation { reason, .. } => {
                self.steps.push(Step {
                    tick: self.last_tick,
                    text: format!("Escalation: {reason}"),
                    took_ms: None,
                    seen: self.seen_pending.take(),
                    warn: true,
                    detail: reason.clone(),
                });
            }
            TraceEvent::Error { message } => {
                self.steps.push(Step {
                    tick: self.last_tick,
                    text: format!("Mistake: {message}"),
                    took_ms: None,
                    seen: self.seen_pending.take(),
                    warn: true,
                    detail: message.clone(),
                });
            }
            // Everything else (screenshots, ledger, planner internals) stays
            // out of the step list.
            _ => {}
        }
    }

    /// Selects a row, or clears the selection when the same row is clicked.
    pub fn select(&mut self, index: usize) {
        self.selected = if self.selected == Some(index) {
            None
        } else {
            Some(index)
        };
    }
}

fn correct(text: &str) -> ClientMessage {
    ClientMessage::Command(SessionCommand::Correct {
        text: text.to_string(),
    })
}

/// Microphone toggle line, for the UI to send back.
#[must_use]
pub fn microphone_message(on: bool) -> ClientMessage {
    ClientMessage::Control(ControlMessage::Microphone { on })
}

/// The action in words, e.g. "Click Compose button".
#[must_use]
pub fn action_words(action: &Action, target: &str) -> String {
    match action {
        Action::Click { button, count, .. } => match (button, *count) {
            (agent_types::desktop::MouseButton::Right, _) => {
                format!("Right-click {target}")
            }
            (_, count) if count > 1 => format!("Double-click {target}"),
            _ => format!("Click {target}"),
        },
        Action::Hover { .. } => format!("Hover over {target}"),
        Action::Type { .. } => format!("Type into {target}"),
        Action::Fill { submit, .. } => {
            if *submit {
                format!("Fill and submit {target}")
            } else {
                format!("Fill {target}")
            }
        }
        Action::Press { combo } => format!("Press {combo}"),
        Action::Scroll { dy, .. } => {
            let direction = if *dy >= 0 { "down" } else { "up" };
            format!("Scroll {direction} over {target}")
        }
        Action::Wait { ms } => format!("Wait {ms} ms"),
    }
}

fn action_detail(action: &Action, took_ms: u64, text: &str) -> String {
    let at = match action {
        Action::Click { at, button, count } => format!(
            "{} {} {} at {:.2}, {:.2}",
            count_word(*count),
            button_word(button),
            "click",
            at.x,
            at.y
        ),
        _ => String::new(),
    };
    if at.is_empty() {
        format!("{text} ({took_ms} ms)")
    } else {
        format!("{text}\n{at}, took {took_ms} ms")
    }
}

fn count_word(count: u8) -> &'static str {
    if count > 1 { "double" } else { "single" }
}

fn button_word(button: &agent_types::desktop::MouseButton) -> &'static str {
    match button {
        agent_types::desktop::MouseButton::Left => "left",
        agent_types::desktop::MouseButton::Middle => "middle",
        agent_types::desktop::MouseButton::Right => "right",
    }
}

/// Pulls the planner's `seen` sentence out of a planner response.
fn parse_seen(text: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    value.get("seen")?.as_str().map(str::to_string)
}
#[cfg(test)]
mod tests {
    use super::*;
    use agent_types::desktop::{Key, KeyCombo, Modifier, MouseButton};
    use agent_types::geometry::NormPoint;

    fn status(json: &str) -> ServerMessage {
        serde_json::from_str(json).expect("valid status line")
    }

    fn trace(json: &str) -> ServerMessage {
        serde_json::from_str(json).expect("valid trace line")
    }

    #[test]
    fn initial_state_is_idle_with_a_question_placeholder() {
        let state = UiState::new();
        assert_eq!(state.dot(), Dot::Idle);
        assert_eq!(state.dot_text(), "Idle");
        assert_eq!(state.entry_placeholder(), "What should I do?");
        assert!(!state.run_active());
    }

    #[test]
    fn running_changes_dot_placeholder_and_stop_visibility() {
        let mut state = UiState::new();
        state.apply(&status(r#"{"type":"status","status":{"state":"running"}}"#));
        assert_eq!(state.dot(), Dot::Running);
        assert_eq!(state.dot_text(), "Running");
        assert!(state.run_active());
        assert_eq!(state.entry_placeholder(), "Change what I'm doing...");
        state.apply(&status(
            r#"{"type":"status","status":{"state":"done","message":"The report is on its way."}}"#,
        ));
        assert_eq!(state.entry_placeholder(), "Done: The report is on its way.");
        state.apply(&status(
            r#"{"type":"status","status":{"state":"failed","reason":"The screen went away mid-run."}}"#,
        ));
        assert_eq!(
            state.entry_placeholder(),
            "Failed: The screen went away mid-run."
        );
    }

    #[test]
    fn waiting_and_paused_are_amber_and_done_failed_cancelled_follow() {
        let mut state = UiState::new();
        for (line, dot, text) in [
            (
                r#"{"type":"status","status":{"state":"paused"}}"#,
                Dot::Paused,
                "Paused",
            ),
            (
                r#"{"type":"status","status":{"state":"awaiting_confirmation","question":"Delete?"}}"#,
                Dot::Waiting,
                "Waiting for you",
            ),
            (
                r#"{"type":"status","status":{"state":"needs_user","question":"Which one?"}}"#,
                Dot::Waiting,
                "Waiting for you",
            ),
            (
                r#"{"type":"status","status":{"state":"done","message":"Sent"}}"#,
                Dot::Done,
                "Done",
            ),
            (
                r#"{"type":"status","status":{"state":"failed","reason":"no"}}"#,
                Dot::Failed,
                "Failed",
            ),
            (
                r#"{"type":"status","status":{"state":"cancelled"}}"#,
                Dot::Cancelled,
                "Cancelled",
            ),
        ] {
            state.apply(&status(line));
            assert_eq!(state.dot(), dot);
            assert_eq!(state.dot_text(), text);
        }
    }

    #[test]
    fn entry_sends_start_when_idle_and_correct_while_running() {
        let mut state = UiState::new();
        assert_eq!(
            state.entry_message("Open mail"),
            Some(ClientMessage::Command(SessionCommand::Start {
                goal: "Open mail".into()
            }))
        );
        state.apply(&status(r#"{"type":"status","status":{"state":"running"}}"#));
        assert_eq!(
            state.entry_message("not that one"),
            Some(correct("not that one"))
        );
        assert_eq!(state.entry_message("   "), None);
    }

    #[test]
    fn needs_user_reply_starts_a_new_run_carrying_goal_question_and_reply() {
        let mut state = UiState::new();
        state.apply(&status(r#"{"type":"status","status":{"state":"running"}}"#));
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"run_started","goal":"Email the report","policy":"split"}}"#,
        ));
        state.apply(&status(
            r#"{"type":"status","status":{"state":"needs_user","question":"Which address?"}}"#,
        ));
        // The run ended with needs_user, so the reply is a new start.
        assert_eq!(
            state.entry_message("report@example.com"),
            Some(ClientMessage::Command(SessionCommand::Start {
                goal: "Email the report (question: Which address?; answer: report@example.com)"
                    .into()
            }))
        );
    }

    #[test]
    fn needs_user_without_a_previous_goal_starts_with_the_reply_as_the_goal() {
        let mut state = UiState::new();
        state.apply(&status(
            r#"{"type":"status","status":{"state":"needs_user","question":"Which one?"}}"#,
        ));
        assert_eq!(
            state.entry_message("the blue one"),
            Some(ClientMessage::Command(SessionCommand::Start {
                goal: "the blue one".into()
            }))
        );
    }

    #[test]
    fn steps_carry_tick_text_time_and_seen() {
        let mut state = UiState::new();
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"run_started","goal":"g","policy":"p"}}"#,
        ));
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"planner_response","tick":1,"text":"{\"seen\":\"The inbox is open.\"}","latency_ms":900,"usage":{"prompt_tokens":0,"completion_tokens":0,"cached_tokens":0}}}"#,
        ));
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"action_exec","tick":1,"action":{"action":"click","at":{"x":0.42,"y":0.18},"button":"left","count":1},"target":"Compose button","took_ms":52}}"#,
        ));
        assert_eq!(state.steps.len(), 1);
        let step = &state.steps[0];
        assert_eq!(step.tick, 1);
        assert_eq!(step.text, "Click Compose button");
        assert_eq!(step.took_ms, Some(52));
        assert_eq!(step.seen.as_deref(), Some("The inbox is open."));
        assert!(!step.warn);
        assert!(step.detail.contains("Click Compose button"));
    }

    #[test]
    fn escalations_and_mistakes_are_marked_with_an_amber_bar() {
        let mut state = UiState::new();
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"escalation","tick":4,"reason":"login button missing"}}"#,
        ));
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"error","message":"window closed"}}"#,
        ));
        assert_eq!(state.steps.len(), 2);
        assert!(state.steps[0].warn);
        assert!(state.steps[1].warn);
        assert_eq!(state.steps[0].text, "Escalation: login button missing");
        assert_eq!(state.steps[1].text, "Mistake: window closed");
    }

    #[test]
    fn a_new_run_clears_old_steps() {
        let mut state = UiState::new();
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"action_exec","tick":1,"action":{"action":"wait","ms":10},"target":"","took_ms":10}}"#,
        ));
        assert_eq!(state.steps.len(), 1);
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"run_started","goal":"new","policy":"p"}}"#,
        ));
        assert!(state.steps.is_empty());
    }

    #[test]
    fn a_service_notice_is_shown_neutrally_and_a_correction_is_not() {
        let mut state = UiState::new();
        // The service's connecting message arrives as a notice: it goes to
        // the neutral notice slot, never into the steps as if the user said
        // it.
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"notice","text":"connecting to the desktop"}}"#,
        ));
        assert_eq!(state.notice.as_deref(), Some("connecting to the desktop"));
        assert!(state.steps.is_empty());
        // The run starting makes the pre-run notice stale.
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"run_started","goal":"open the mail","policy":"split"}}"#,
        ));
        assert_eq!(state.notice, None);
        // A real correction arrives as a user update, not a notice: the
        // notice slot stays empty.
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"user_update","text":"actually the calendar"}}"#,
        ));
        assert_eq!(state.notice, None);
        assert!(state.steps.is_empty());
    }

    #[test]
    fn microphone_state_is_applied() -> Result<(), serde_json::Error> {
        let mut state = UiState::new();
        assert!(!state.mic_available);
        // An older message without `connecting` still parses, as not
        // connecting.
        state.apply(&serde_json::from_str(
            r#"{"type":"microphone","on":true,"available":true}"#,
        )?);
        assert!(state.mic_available);
        assert!(state.mic_on);
        assert!(!state.mic_connecting);
        // While the session opens the button is on and connecting.
        state.apply(&serde_json::from_str(
            r#"{"type":"microphone","on":true,"available":true,"connecting":true}"#,
        )?);
        assert!(state.mic_on);
        assert!(state.mic_connecting);
        // Once the session is open it is on and no longer connecting.
        state.apply(&serde_json::from_str(
            r#"{"type":"microphone","on":true,"available":true,"connecting":false}"#,
        )?);
        assert!(state.mic_on);
        assert!(!state.mic_connecting);
        Ok::<_, serde_json::Error>(())
    }

    #[test]
    fn action_words_cover_every_action() {
        let at = NormPoint::new(0.5, 0.5);
        assert_eq!(
            action_words(
                &Action::Click {
                    at,
                    button: MouseButton::Left,
                    count: 1
                },
                "Send button"
            ),
            "Click Send button"
        );
        assert_eq!(
            action_words(
                &Action::Click {
                    at,
                    button: MouseButton::Left,
                    count: 2
                },
                "Send button"
            ),
            "Double-click Send button"
        );
        assert_eq!(
            action_words(
                &Action::Click {
                    at,
                    button: MouseButton::Right,
                    count: 1
                },
                "folder"
            ),
            "Right-click folder"
        );
        assert_eq!(
            action_words(&Action::Type { text: "hi".into() }, "field"),
            "Type into field"
        );
        let combo = KeyCombo {
            modifiers: vec![Modifier::Ctrl],
            key: Key::Char('s'),
        };
        assert_eq!(action_words(&Action::Press { combo }, ""), "Press ctrl+s");
        assert_eq!(
            action_words(&Action::Scroll { at, dx: 0, dy: 3 }, "list"),
            "Scroll down over list"
        );
        assert_eq!(action_words(&Action::Wait { ms: 250 }, ""), "Wait 250 ms");
        assert_eq!(
            action_words(&Action::Hover { at }, "menu"),
            "Hover over menu"
        );
    }

    #[test]
    fn summary_names_the_result_and_the_running_goal() {
        let mut state = UiState::new();
        assert_eq!(state.summary(), None);

        state.apply(&status(r#"{"type":"status","status":{"state":"running"}}"#));
        assert_eq!(state.summary(), None);
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"run_started","goal":"Email the report","policy":"split"}}"#,
        ));
        assert_eq!(state.summary(), Some("Goal: Email the report".into()));

        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"run_started","goal":"g","policy":"p"}}"#,
        ));
        state.apply(&status(
            r#"{"type":"status","status":{"state":"awaiting_confirmation","question":"Delete?"}}"#,
        ));
        assert_eq!(state.summary(), Some("Goal: g".into()));

        state.apply(&status(
            r#"{"type":"status","status":{"state":"needs_user","question":"Which one?"}}"#,
        ));
        assert_eq!(state.summary(), Some("Question: Which one?".into()));

        state.apply(&status(
            r#"{"type":"status","status":{"state":"done","message":"Sent."}}"#,
        ));
        assert_eq!(state.summary(), Some("Done: Sent.".into()));

        state.apply(&status(
            r#"{"type":"status","status":{"state":"failed","reason":"screen gone"}}"#,
        ));
        assert_eq!(state.summary(), Some("Failed: screen gone".into()));

        state.apply(&status(
            r#"{"type":"status","status":{"state":"cancelled"}}"#,
        ));
        assert_eq!(state.summary(), Some("Cancelled".into()));
    }

    #[test]
    fn selection_toggles_and_clears_when_the_run_ends() {
        let mut state = UiState::new();
        state.apply(&trace(
            r#"{"type":"trace","event":{"event":"action_exec","tick":1,"action":{"action":"wait","ms":1},"target":"","took_ms":1}}"#,
        ));
        state.select(0);
        assert_eq!(state.selected, Some(0));
        state.select(0);
        assert_eq!(state.selected, None);
        state.select(0);
        state.apply(&status(
            r#"{"type":"status","status":{"state":"done","message":"ok"}}"#,
        ));
        assert_eq!(state.selected, None);
    }
}
