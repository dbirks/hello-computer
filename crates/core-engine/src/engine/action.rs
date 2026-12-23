//! Desktop actions, including interruptible typing.

use std::{sync::Arc, time::Duration};

use agent_types::{Action, DesktopBackend, SessionCommand, SessionStatus, TakeoverEvent};
use tokio::sync::{broadcast, mpsc};

use super::{
    control::{apply_command, apply_takeover, wait_for_duration},
    fill::perform_fill,
    state::{CommandEffect, RunIo, RunState, failed},
};

pub(crate) enum ActionOutcome {
    Completed,
    Interrupted {
        typed: usize,
        total: usize,
    },
    /// A fill stopped part way. `replaced` says whether ctrl+a already ran,
    /// so the ledger line can describe the partial run exactly.
    FillInterrupted {
        replaced: bool,
        typed: usize,
        total: usize,
    },
}

pub(crate) async fn perform_action(
    backend: &Arc<dyn DesktopBackend>,
    action: &Action,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<ActionOutcome, SessionStatus> {
    let result = match action {
        Action::Type { text } => {
            return perform_typing(backend, text, commands, io, takeover, state).await;
        }
        Action::Fill {
            at,
            text,
            replace,
            submit,
        } => {
            return perform_fill(
                backend, *at, text, *replace, *submit, commands, io, takeover, state,
            )
            .await;
        }
        Action::Wait { ms } => {
            return wait_for_duration(Duration::from_millis(*ms), commands, io, takeover, state)
                .await
                .map(|()| ActionOutcome::Completed);
        }
        Action::Click { at, button, count } => backend.click(*at, *button, *count).await,
        Action::Hover { at } => backend.move_pointer(*at).await,
        Action::Press { combo } => backend.press(combo).await,
        Action::Scroll { at, dx, dy } => backend.scroll(*at, *dx, *dy).await,
    };
    result
        .map(|()| ActionOutcome::Completed)
        .map_err(|error| failed(io, format!("desktop action failed: {error}")))
}

/// Cuts text into chunks and types them, checking cancel, corrections,
/// takeover and the deadline between chunks. Shared with `fill`, whose
/// typing part must keep every guarantee plain typing has.
pub(super) async fn perform_typing(
    backend: &Arc<dyn DesktopBackend>,
    text: &str,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<ActionOutcome, SessionStatus> {
    let clusters = grapheme_clusters(text);
    let total = text.chars().count();
    let mut typed = 0usize;

    for chunk in clusters.chunks(20) {
        if let Some(outcome) = typing_control(commands, takeover, io, state, typed, total)? {
            return Ok(outcome);
        }
        let chunk = chunk.concat();
        // Do not drop an input future here: X11 input runs on a blocking task.
        // Finish this small chunk, then handle commands before the next one.
        let result = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(state.deadline) => {
                return Err(failed(io, "maximum run time reached".into()));
            }
            result = backend.type_text(&chunk) => result,
        };
        result.map_err(|error| failed(io, format!("desktop action failed: {error}")))?;
        typed += chunk.chars().count();
        if let Some(outcome) = typing_control(commands, takeover, io, state, typed, total)? {
            return Ok(outcome);
        }
    }
    Ok(ActionOutcome::Completed)
}

/// Checks for commands and takeover events between fill steps. Returns
/// `Some` when the fill must stop part way, with what was done so far.
pub(super) fn typing_control(
    commands: &mut mpsc::Receiver<SessionCommand>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    io: &mut RunIo<'_>,
    state: &mut RunState,
    typed: usize,
    total: usize,
) -> Result<Option<ActionOutcome>, SessionStatus> {
    if tokio::time::Instant::now() >= state.deadline {
        return Err(failed(io, "maximum run time reached".into()));
    }
    let mut corrected = false;
    let mut pause_seen = false;

    loop {
        match takeover.try_recv() {
            Ok(TakeoverEvent::DoubleEscape) => {
                if let Some(status) = apply_takeover(TakeoverEvent::DoubleEscape, io, state) {
                    return Err(status);
                }
            }
            Ok(TakeoverEvent::PointerMoved) => {
                if let Some(status) = apply_takeover(TakeoverEvent::PointerMoved, io, state) {
                    return Err(status);
                }
                pause_seen = true;
            }
            Err(broadcast::error::TryRecvError::Empty) => break,
            Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(broadcast::error::TryRecvError::Closed) => {
                state.takeover_open = false;
                break;
            }
        }
    }

    loop {
        match commands.try_recv() {
            Ok(command) => match apply_command(command, state, io) {
                CommandEffect::Cancelled => return Err(SessionStatus::Cancelled),
                CommandEffect::Corrected => corrected = true,
                CommandEffect::Paused => pause_seen = true,
                CommandEffect::Resumed | CommandEffect::Continue => {}
            },
            Err(mpsc::error::TryRecvError::Empty) => break,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                state.commands_open = false;
                break;
            }
        }
    }

    if corrected {
        // A correction is also an explicit request to resume.
        state.paused = false;
        io.status(SessionStatus::Running);
        return Ok(Some(ActionOutcome::Interrupted { typed, total }));
    }
    if pause_seen || state.paused {
        if state.paused {
            io.status(SessionStatus::Paused);
        } else {
            io.status(SessionStatus::Running);
        }
        return Ok(Some(ActionOutcome::Interrupted { typed, total }));
    }
    Ok(None)
}

/// Split without splitting the common multi-codepoint grapheme sequences used
/// in desktop text: combining marks, emoji modifiers/ZWJ sequences and flags.
fn grapheme_clusters(text: &str) -> Vec<&str> {
    let mut clusters = Vec::new();
    let mut start = 0usize;
    let mut previous = None;
    let mut regional_count = 0usize;

    for (index, ch) in text.char_indices() {
        let boundary = match previous {
            None => true,
            Some('\r') if ch == '\n' => false,
            Some(_) if is_grapheme_extend(ch) || ch == '\u{200d}' => false,
            Some('\u{200d}') => false,
            Some(previous)
                if is_regional_indicator(ch)
                    && is_regional_indicator(previous)
                    && regional_count % 2 == 1 =>
            {
                false
            }
            Some(_) => true,
        };
        if boundary && index > start {
            clusters.push(&text[start..index]);
            start = index;
            regional_count = 0;
        }
        if is_regional_indicator(ch) {
            regional_count += 1;
        }
        previous = Some(ch);
    }
    if start < text.len() {
        clusters.push(&text[start..]);
    }
    clusters
}

fn is_grapheme_extend(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036f
            | 0x1ab0..=0x1aff
            | 0x1dc0..=0x1dff
            | 0x20d0..=0x20ff
            | 0xfe00..=0xfe0f
            | 0xfe20..=0xfe2f
            | 0x1f3fb..=0x1f3ff
            | 0xe0020..=0xe007f
            | 0xe0100..=0xe01ef
    )
}

fn is_regional_indicator(ch: char) -> bool {
    matches!(ch as u32, 0x1f1e6..=0x1f1ff)
}

pub(crate) fn same_action(previous: &Action, current: &Action) -> bool {
    match (previous, current) {
        (
            Action::Click {
                at: previous_at,
                button: previous_button,
                count: previous_count,
            },
            Action::Click {
                at: current_at,
                button: current_button,
                count: current_count,
            },
        ) => {
            previous_button == current_button
                && previous_count == current_count
                && points_close(*previous_at, *current_at)
        }
        (Action::Hover { at: previous }, Action::Hover { at: current }) => {
            points_close(*previous, *current)
        }
        (
            Action::Scroll {
                at: previous_at,
                dx: previous_dx,
                dy: previous_dy,
            },
            Action::Scroll {
                at: current_at,
                dx: current_dx,
                dy: current_dy,
            },
        ) => {
            previous_dx == current_dx
                && previous_dy == current_dy
                && points_close(*previous_at, *current_at)
        }
        (Action::Type { text: previous }, Action::Type { text: current }) => previous == current,
        (
            Action::Fill {
                at: previous_at,
                text: previous_text,
                replace: previous_replace,
                submit: previous_submit,
            },
            Action::Fill {
                at: current_at,
                text: current_text,
                replace: current_replace,
                submit: current_submit,
            },
        ) => {
            previous_text == current_text
                && previous_replace == current_replace
                && previous_submit == current_submit
                && points_close(*previous_at, *current_at)
        }
        (Action::Press { combo: previous }, Action::Press { combo: current }) => {
            previous == current
        }
        (Action::Wait { .. }, Action::Wait { .. }) => true,
        _ => false,
    }
}

fn points_close(a: agent_types::NormPoint, b: agent_types::NormPoint) -> bool {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    (dx * dx + dy * dy).sqrt() <= 0.01
}

#[cfg(test)]
mod tests {
    use super::grapheme_clusters;

    #[test]
    fn clusters_keep_combining_marks_and_emoji_together() {
        assert_eq!(grapheme_clusters("e\u{301}x"), vec!["e\u{301}", "x"]);
        assert_eq!(
            grapheme_clusters("👩\u{200d}💻!"),
            vec!["👩\u{200d}💻", "!"]
        );
        assert_eq!(grapheme_clusters("🇺🇸x"), vec!["🇺🇸", "x"]);
    }

    #[test]
    fn empty_text_has_no_clusters() {
        assert!(grapheme_clusters("").is_empty());
    }
}
