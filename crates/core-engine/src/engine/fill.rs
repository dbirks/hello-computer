//! Runs one `Action::Fill` as smaller backend steps: click, optional
//! select-all, chunked typing, optional Enter. Every guarantee plain actions
//! have (cancel, corrections, takeover, the deadline, chunked typing) must
//! still hold between the parts.

use std::sync::Arc;

use agent_types::{
    DesktopBackend, Key, KeyCombo, Modifier, MouseButton, NormPoint, SessionCommand, SessionStatus,
    TakeoverEvent,
};
use tokio::sync::{broadcast, mpsc};

use super::{
    action::{ActionOutcome, perform_typing, typing_control},
    state::{RunIo, RunState, failed},
};

/// The combos a fill needs. Built directly because they are fixed: parsing a
/// string could only fail on a bug in this file.
fn select_all() -> KeyCombo {
    KeyCombo {
        modifiers: vec![Modifier::Ctrl],
        key: Key::Char('a'),
    }
}

fn enter() -> KeyCombo {
    KeyCombo {
        modifiers: Vec::new(),
        key: Key::Enter,
    }
}

fn backspace() -> KeyCombo {
    KeyCombo {
        modifiers: Vec::new(),
        key: Key::Backspace,
    }
}

#[allow(clippy::too_many_arguments)] // one argument per backend call plus the run plumbing
pub(super) async fn perform_fill(
    backend: &Arc<dyn DesktopBackend>,
    at: NormPoint,
    text: &str,
    replace: bool,
    submit: bool,
    commands: &mut mpsc::Receiver<SessionCommand>,
    io: &mut RunIo<'_>,
    takeover: &mut broadcast::Receiver<TakeoverEvent>,
    state: &mut RunState,
) -> Result<ActionOutcome, SessionStatus> {
    let total = text.chars().count();
    // Every later step assumes the field has focus, so a failed click stops
    // the fill here and types nothing.
    backend
        .click(at, MouseButton::Left, 1)
        .await
        .map_err(|error| failed(io, format!("desktop action failed: {error}")))?;
    // A cancel or correction that arrived with the click stops the fill here.
    if typing_control(commands, takeover, io, state, 0, total)?.is_some() {
        return Ok(ActionOutcome::FillInterrupted {
            replaced: false,
            typed: 0,
            total,
        });
    }
    let mut replaced = false;
    if replace {
        backend
            .press(&select_all())
            .await
            .map_err(|error| failed(io, format!("desktop action failed: {error}")))?;
        replaced = true;
        // With no text to type, the selection is the whole edit: one
        // BackSpace removes it and leaves the field empty. Typing over a
        // selection would replace it, but nothing is typed here.
        if text.is_empty() {
            backend
                .press(&backspace())
                .await
                .map_err(|error| failed(io, format!("desktop action failed: {error}")))?;
        }
    }
    // The typing part keeps every plain-typing guarantee: chunks of at most
    // 20 graphemes, cancel, corrections, takeover and the deadline between
    // them.
    if let ActionOutcome::Interrupted { typed, .. } =
        perform_typing(backend, text, commands, io, takeover, state).await?
    {
        return Ok(ActionOutcome::FillInterrupted {
            replaced,
            typed,
            total,
        });
    }
    // Nothing submits unless the whole fill ran: a pause or correction that
    // arrived during typing stops the fill before Enter.
    if typing_control(commands, takeover, io, state, total, total)?.is_some() {
        return Ok(ActionOutcome::FillInterrupted {
            replaced,
            typed: total,
            total,
        });
    }
    if submit {
        backend
            .press(&enter())
            .await
            .map_err(|error| failed(io, format!("desktop action failed: {error}")))?;
    }
    Ok(ActionOutcome::Completed)
}
