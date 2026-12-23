//! One readable line per trace event, the shape `agent replay` prints.
//! `inspect_last_trace` and `get_status` share it so both answers read the
//! same.

use agent_types::{Action, MouseButton, TakeoverEvent, TraceEvent, VoiceIntent};

/// Renders timed events as lines of `<seconds>  <sentence>`.
#[must_use]
pub fn render(events: &[(u64, TraceEvent)]) -> String {
    events
        .iter()
        .map(|(t_ms, event)| render_one(*t_ms, event))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Renders one event as `<seconds>  <sentence>`.
#[must_use]
pub fn render_one(t_ms: u64, event: &TraceEvent) -> String {
    format!("{:>8.1}s  {}", t_ms as f64 / 1000.0, describe(event))
}

/// One sentence per event. Everything here is human-readable on purpose.
fn describe(event: &TraceEvent) -> String {
    match event {
        TraceEvent::RunStarted { goal, policy } => {
            format!("run started: {goal} (policy {policy})")
        }
        TraceEvent::VoiceEvent { intent } => format!("voice: {}", describe_intent(intent)),
        TraceEvent::UserUpdate { text } => format!("user: {}", one_line(text, 120)),
        TraceEvent::Notice { text } => format!("notice: {}", one_line(text, 120)),
        TraceEvent::GoalRestated {
            tick,
            goal,
            latency_ms,
        } => {
            format!(
                "tick {tick}: restated the goal in {latency_ms} ms: {}",
                one_line(goal, 120)
            )
        }
        TraceEvent::PlannerRequest { tick, effort, .. } => {
            format!("tick {tick}: asked the planner (effort {effort})")
        }
        TraceEvent::PlannerResponse {
            tick,
            text,
            latency_ms,
            usage,
            ..
        } => format!(
            "tick {tick}: planner answered in {latency_ms} ms ({} prompt, {} completion, {} cached tokens): {}",
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_tokens,
            one_line(text, 100)
        ),
        TraceEvent::DeciderTick {
            tick,
            answers,
            latency_ms,
            ..
        } => format!(
            "tick {tick}: decider answered {} questions in {latency_ms} ms",
            answers.len()
        ),
        TraceEvent::ActionExec {
            tick,
            action,
            target,
            took_ms,
        } => format!(
            "tick {tick}: {} \"{target}\" ({took_ms} ms)",
            describe_action(action)
        ),
        TraceEvent::ScreenDiff { tick, changed } => {
            format!("tick {tick}: {:.0}% of the screen changed", changed * 100.0)
        }
        TraceEvent::Escalation { tick, reason } => format!("tick {tick}: escalated: {reason}"),
        TraceEvent::Ledger { tick, line } => {
            format!("tick {tick}: ledger: {}", one_line(line, 120))
        }
        TraceEvent::Compaction {
            before_tokens,
            after_tokens,
        } => format!("compacted the ledger: {before_tokens} -> {after_tokens} tokens"),
        TraceEvent::Confirmation {
            tick,
            question,
            approved,
        } => format!(
            "tick {tick}: confirmation {}: {question}",
            if *approved { "approved" } else { "rejected" }
        ),
        TraceEvent::Takeover { kind } => match kind {
            TakeoverEvent::DoubleEscape => {
                "the user pressed Escape twice and took control".to_string()
            }
            TakeoverEvent::PointerMoved => {
                "the physical mouse moved and paused the run".to_string()
            }
        },
        TraceEvent::OracleResult { passed, detail } => format!(
            "check {}: {detail}",
            if *passed { "passed" } else { "failed" }
        ),
        TraceEvent::RunFinished { outcome, message } => {
            format!("run finished: {outcome}: {message}")
        }
        TraceEvent::Error { message } => format!("error: {message}"),
    }
}

/// A short name for an action, such as `click` or `double click`.
fn describe_action(action: &Action) -> String {
    match action {
        Action::Click { button, count, .. } => match (button, count) {
            (MouseButton::Left, 2) => "double click".to_string(),
            (MouseButton::Right, _) => "right click".to_string(),
            _ => "click".to_string(),
        },
        Action::Hover { .. } => "hover".to_string(),
        Action::Type { .. } => "type".to_string(),
        Action::Fill { .. } => "fill".to_string(),
        Action::Press { combo } => format!("key {combo}"),
        Action::Scroll { dy, .. } => {
            if *dy < 0 {
                "scroll up".to_string()
            } else {
                "scroll down".to_string()
            }
        }
        Action::Wait { .. } => "wait".to_string(),
    }
}

fn describe_intent(intent: &VoiceIntent) -> String {
    match intent {
        VoiceIntent::Delegate { instruction } => format!("delegate \"{instruction}\""),
        VoiceIntent::Interrupt { correction } => format!("interrupt \"{correction}\""),
        VoiceIntent::Cancel => "cancel".to_string(),
    }
}

/// Collapses whitespace and cuts long text, so one event stays one line.
fn one_line(text: &str, limit: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= limit {
        return collapsed;
    }
    let mut cut: String = collapsed.chars().take(limit).collect();
    cut.push_str("...");
    cut
}
