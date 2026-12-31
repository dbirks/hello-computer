//! GTK4 top-center floating pill.
//!
//! The [`PillUi`] implementation is deliberately independent of GTK. It sends
//! commands over a standard MPSC channel; the GTK main loop drains that channel
//! from a short-lived timer callback. This keeps all GTK objects on their
//! required thread and also makes the command bridge usable in display-less
//! unit tests.

use crate::{
    cua::safety::KillSwitch,
    ui::{ConfirmDecision, ConfirmPrompt, PillStatus, PillUi},
};
use gtk4::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc as tokio_mpsc, oneshot};

/// Receives commands intended for the GTK main loop.
pub type PillUiReceiver = Receiver<PillCommand>;

/// Commands sent from any thread to the GTK pill.
pub enum PillCommand {
    SetStatus(PillStatus),
    SetReplyText(String),
    AppendReplyDelta(String),
    SetMuted(bool),
    SetTtsEnabled(bool),
    RequestConfirmation {
        prompt: ConfirmPrompt,
        reply_tx: oneshot::Sender<ConfirmDecision>,
    },
    Quit,
}

impl std::fmt::Debug for PillCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SetStatus(status) => f.debug_tuple("SetStatus").field(status).finish(),
            Self::SetReplyText(text) => f.debug_tuple("SetReplyText").field(text).finish(),
            Self::AppendReplyDelta(delta) => {
                f.debug_tuple("AppendReplyDelta").field(delta).finish()
            }
            Self::SetMuted(muted) => f.debug_tuple("SetMuted").field(muted).finish(),
            Self::SetTtsEnabled(enabled) => f.debug_tuple("SetTtsEnabled").field(enabled).finish(),
            Self::RequestConfirmation { prompt, .. } => f
                .debug_struct("RequestConfirmation")
                .field("prompt", prompt)
                .finish_non_exhaustive(),
            Self::Quit => f.write_str("Quit"),
        }
    }
}

/// Events emitted by buttons in the pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillUserEvent {
    ToggleMute(bool),
    ToggleTts(bool),
    Stop,
}

/// Backwards-compatible name for the action channel's stop event.
///
/// The stop button uses `PillAction::Stop`; the other events remain available
/// under the more descriptive `PillUserEvent` name.
pub type PillAction = PillUserEvent;

/// A thread-safe, cloneable handle for the asynchronous pill interface.
#[derive(Clone)]
pub struct GtkPillHandle {
    command_tx: Sender<PillCommand>,
    user_tx: tokio_mpsc::UnboundedSender<PillUserEvent>,
}

impl GtkPillHandle {
    /// Return the sender for events emitted by the pill's buttons.
    ///
    /// `create_pill_channel` returns the receiving end for the caller's event
    /// loop; this accessor supplies the corresponding sending end to
    /// `run_gtk_pill` without changing that channel factory's public shape.
    pub fn user_sender(&self) -> tokio_mpsc::UnboundedSender<PillUserEvent> {
        self.user_tx.clone()
    }

    /// Alias for [`GtkPillHandle::user_sender`].
    pub fn user_tx(&self) -> tokio_mpsc::UnboundedSender<PillUserEvent> {
        self.user_sender()
    }

    /// Ask the GTK loop to close the pill.
    pub fn quit(&self) {
        self.queue(PillCommand::Quit);
    }

    fn queue(&self, command: PillCommand) -> bool {
        if self.command_tx.send(command).is_err() {
            tracing::warn!("GTK pill command receiver is closed");
            return false;
        }
        true
    }
}

#[async_trait::async_trait]
impl PillUi for GtkPillHandle {
    async fn set_status(&self, status: PillStatus) {
        self.queue(PillCommand::SetStatus(status));
    }

    async fn set_reply_text(&self, text: String) {
        self.queue(PillCommand::SetReplyText(text));
    }

    async fn append_reply_delta(&self, delta: &str) {
        self.queue(PillCommand::AppendReplyDelta(delta.to_owned()));
    }

    async fn set_muted(&self, muted: bool) {
        self.queue(PillCommand::SetMuted(muted));
    }

    async fn set_tts_enabled(&self, enabled: bool) {
        self.queue(PillCommand::SetTtsEnabled(enabled));
    }

    async fn request_confirmation(&self, prompt: ConfirmPrompt) -> ConfirmDecision {
        let (reply_tx, reply_rx) = oneshot::channel();
        let timeout = Duration::from_secs(prompt.timeout_secs);
        if !self.queue(PillCommand::RequestConfirmation { prompt, reply_tx }) {
            // A missing UI must fail closed, never approve an action.
            return ConfirmDecision::Denied;
        }

        // The GTK pump also enforces this deadline so the banner can count
        // down. The handle-side timeout is a fail-safe for a missing/broken
        // GTK loop and makes the no-display behavior deterministic.
        match tokio::time::timeout(timeout, reply_rx).await {
            Ok(Ok(decision)) => decision,
            Ok(Err(_)) => ConfirmDecision::Denied,
            Err(_) => ConfirmDecision::TimedOut,
        }
    }
}

/// Create the command and user-event channels used by the GTK pill.
pub fn create_pill_channel() -> (
    GtkPillHandle,
    PillUiReceiver,
    tokio_mpsc::UnboundedReceiver<PillUserEvent>,
) {
    let (command_tx, command_rx) = mpsc::channel();
    let (user_tx, user_rx) = tokio_mpsc::unbounded_channel();
    (
        GtkPillHandle {
            command_tx,
            user_tx,
        },
        command_rx,
        user_rx,
    )
}

/// Initial state for the optional visual demonstration window.
#[derive(Debug, Clone)]
pub struct DemoPillState {
    pub status: PillStatus,
    pub reply: String,
    pub confirm_prompt: Option<ConfirmPrompt>,
    pub auto_close_secs: Option<u64>,
}

/// Return the exact CSS color used by the status dot.
pub fn status_color(status: PillStatus) -> &'static str {
    match status {
        PillStatus::Idle => "#6b7280",
        PillStatus::Listening => "#22c55e",
        PillStatus::Acting => "#3b82f6",
        PillStatus::Confirm => "#f59e0b",
        PillStatus::Error => "#ef4444",
    }
}

/// Return the modifier class used by the status dot.
pub fn status_css_class(status: PillStatus) -> &'static str {
    match status {
        PillStatus::Idle => "pill-status-idle",
        PillStatus::Listening => "pill-status-listening",
        PillStatus::Acting => "pill-status-acting",
        PillStatus::Confirm => "pill-status-confirm",
        PillStatus::Error => "pill-status-error",
    }
}

fn status_text(status: PillStatus) -> &'static str {
    match status {
        PillStatus::Idle => "Idle",
        PillStatus::Listening => "Listening...",
        PillStatus::Acting => "Acting...",
        PillStatus::Confirm => "Confirmation required",
        PillStatus::Error => "Error",
    }
}

fn pill_css(composited: bool) -> String {
    let (surface_background, radius, border) = if composited {
        (
            "rgba(20, 22, 28, 0.94)",
            "20px",
            "rgba(255, 255, 255, 0.14)",
        )
    } else {
        // X11 servers without a compositor cannot reliably show alpha or
        // rounded window surfaces. Keep the same layout with an opaque panel.
        ("#14161c", "0px", "#4b5563")
    };
    format!(
        r#"
        .pill-window {{ background-color: transparent; }}
        .pill-surface {{
            background-color: {surface_background};
            border: 1px solid {border};
            border-radius: {radius};
            color: #f3f4f6;
            padding: 12px;
        }}
        .pill-status-dot {{
            min-width: 10px;
            min-height: 10px;
            border-radius: 50%;
        }}
        .pill-status-idle {{ background-color: #6b7280; }}
        .pill-status-listening {{ background-color: #22c55e; }}
        .pill-status-acting {{ background-color: #3b82f6; }}
        .pill-status-confirm {{ background-color: #f59e0b; }}
        .pill-status-error {{ background-color: #ef4444; }}
        .pill-reply {{ font-size: 13px; }}
        .pill-btn {{
            background-color: #2a2d35;
            color: #f3f4f6;
            border: 1px solid #4b5563;
            border-radius: 10px;
            padding: 4px 8px;
        }}
        .pill-btn-active {{ background-color: #365a7d; }}
        .pill-stop {{ background-color: #7f1d1d; border-color: #ef4444; }}
        .pill-confirm-banner {{
            border: 1px solid #f59e0b;
            border-radius: 12px;
            padding: 8px;
        }}
        .pill-confirm-action {{ color: #fbbf24; font-weight: bold; }}
        .pill-confirm-reason {{ color: #f3f4f6; }}
        .pill-confirm-countdown {{ color: #fbbf24; }}
        .pill-confirm {{ background-color: #166534; border-color: #22c55e; }}
        .pill-deny {{ background-color: #7f1d1d; border-color: #ef4444; }}
        "#
    )
}

struct PillWidgets {
    window: gtk4::ApplicationWindow,
    surface: gtk4::Box,
    status_dot: gtk4::Box,
    reply_label: gtk4::Label,
    mic_button: gtk4::Button,
    tts_button: gtk4::Button,
    stop_button: gtk4::Button,
    confirm_button: gtk4::Button,
    deny_button: gtk4::Button,
    confirm_banner: gtk4::Box,
    confirm_action: gtk4::Label,
    confirm_reason: gtk4::Label,
    confirm_countdown: gtk4::Label,
    // The display owns a reference too; retaining it makes the intended
    // lifetime explicit and avoids relying on provider cleanup ordering.
    _css_provider: gtk4::CssProvider,
}

fn make_button(label: &str, extra_class: &str) -> gtk4::Button {
    let button = gtk4::Button::with_label(label);
    button.add_css_class("pill-btn");
    if !extra_class.is_empty() {
        button.add_css_class(extra_class);
    }
    button.set_focusable(false);
    button.set_can_focus(false);
    button.set_focus_on_click(false);
    button
}

fn make_wrapping_label(text: &str, lines: i32) -> gtk4::Label {
    let label = gtk4::Label::new(Some(text));
    label.set_wrap(true);
    label.set_lines(lines);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    label.set_xalign(0.0);
    label
}

fn build_widgets(window: &gtk4::ApplicationWindow, display: &gdk::Display) -> PillWidgets {
    let css_provider = gtk4::CssProvider::new();
    // GTK 4.12 renamed this method to `load_from_string`; the crate's
    // default GTK 4 API uses the equivalent `load_from_data` entry point.
    css_provider.load_from_data(&pill_css(display.is_composited()));
    gtk4::style_context_add_provider_for_display(
        display,
        &css_provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let surface = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    surface.add_css_class("pill-surface");
    surface.set_width_request(380);

    let top_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    top_row.set_valign(gtk4::Align::Center);
    let status_dot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    status_dot.set_width_request(10);
    status_dot.set_height_request(10);
    status_dot.set_valign(gtk4::Align::Center);
    status_dot.add_css_class("pill-status-dot");
    status_dot.add_css_class(status_css_class(PillStatus::Idle));

    let reply_label = make_wrapping_label(status_text(PillStatus::Idle), 3);
    reply_label.set_hexpand(true);
    reply_label.set_max_width_chars(34);
    reply_label.add_css_class("pill-reply");

    let mic_button = make_button("Mic", "");
    let tts_button = make_button("TTS Off", "");
    let stop_button = make_button("Stop", "pill-stop");
    top_row.append(&status_dot);
    top_row.append(&reply_label);
    top_row.append(&mic_button);
    top_row.append(&tts_button);
    top_row.append(&stop_button);
    surface.append(&top_row);

    let confirm_banner = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    confirm_banner.add_css_class("pill-confirm-banner");
    confirm_banner.set_visible(false);
    let confirm_action = make_wrapping_label("", 3);
    confirm_action.set_max_width_chars(46);
    confirm_action.add_css_class("pill-confirm-action");
    let confirm_reason = make_wrapping_label("", 3);
    confirm_reason.set_max_width_chars(46);
    confirm_reason.add_css_class("pill-confirm-reason");
    let confirm_countdown = gtk4::Label::new(Some("60s"));
    confirm_countdown.add_css_class("pill-confirm-countdown");
    confirm_countdown.set_halign(gtk4::Align::End);
    let confirm_buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let confirm_button = make_button("Confirm", "pill-confirm");
    let deny_button = make_button("Deny", "pill-deny");
    confirm_buttons.append(&confirm_button);
    confirm_buttons.append(&deny_button);
    confirm_banner.append(&confirm_action);
    confirm_banner.append(&confirm_reason);
    confirm_banner.append(&confirm_countdown);
    confirm_banner.append(&confirm_buttons);
    surface.append(&confirm_banner);

    window.set_child(Some(&surface));
    PillWidgets {
        window: window.clone(),
        surface,
        status_dot,
        reply_label,
        mic_button,
        tts_button,
        stop_button,
        confirm_button,
        deny_button,
        confirm_banner,
        confirm_action,
        confirm_reason,
        confirm_countdown,
        _css_provider: css_provider,
    }
}

struct ActiveConfirmation {
    prompt: ConfirmPrompt,
    reply_tx: Option<oneshot::Sender<ConfirmDecision>>,
    deadline: Instant,
    previous_status: PillStatus,
}

struct PillState {
    status: PillStatus,
    reply: String,
    muted: bool,
    tts_enabled: bool,
    confirmation: Option<ActiveConfirmation>,
    last_activity: Instant,
    hovered: bool,
    faded: bool,
}

impl PillState {
    fn new() -> Self {
        Self {
            status: PillStatus::Idle,
            reply: String::new(),
            muted: false,
            tts_enabled: false,
            confirmation: None,
            last_activity: Instant::now(),
            hovered: false,
            faded: false,
        }
    }
}

struct PillController {
    app: gtk4::Application,
    window_title: String,
    widgets: PillWidgets,
    state: RefCell<PillState>,
    user_tx: tokio_mpsc::UnboundedSender<PillUserEvent>,
    kill_switch: KillSwitch,
}

fn remaining_seconds(deadline: Instant) -> u64 {
    let remaining = deadline.saturating_duration_since(Instant::now());
    remaining
        .as_secs()
        .saturating_add(u64::from(remaining.subsec_nanos() != 0))
}

fn render_reply(controller: &PillController) {
    let reply = {
        let state = controller.state.borrow();
        if state.reply.is_empty() {
            status_text(state.status).to_owned()
        } else {
            state.reply.clone()
        }
    };
    controller.widgets.reply_label.set_text(&reply);
}

fn render_status(controller: &PillController) {
    let status = controller.state.borrow().status;
    for class in [
        "pill-status-idle",
        "pill-status-listening",
        "pill-status-acting",
        "pill-status-confirm",
        "pill-status-error",
    ] {
        controller.widgets.status_dot.remove_css_class(class);
    }
    controller
        .widgets
        .status_dot
        .add_css_class(status_css_class(status));
    render_reply(controller);
}

fn render_toggles(controller: &PillController) {
    let (muted, tts_enabled) = {
        let state = controller.state.borrow();
        (state.muted, state.tts_enabled)
    };
    controller
        .widgets
        .mic_button
        .set_label(if muted { "Muted" } else { "Mic" });
    controller
        .widgets
        .tts_button
        .set_label(if tts_enabled { "TTS On" } else { "TTS Off" });
    if muted {
        controller
            .widgets
            .mic_button
            .add_css_class("pill-btn-active");
    } else {
        controller
            .widgets
            .mic_button
            .remove_css_class("pill-btn-active");
    }
    if tts_enabled {
        controller
            .widgets
            .tts_button
            .add_css_class("pill-btn-active");
    } else {
        controller
            .widgets
            .tts_button
            .remove_css_class("pill-btn-active");
    }
}

fn render_confirmation(controller: &PillController) {
    let confirmation = {
        let state = controller.state.borrow();
        state.confirmation.as_ref().map(|active| {
            (
                active.prompt.action_summary.clone(),
                active.prompt.reason.clone(),
                remaining_seconds(active.deadline),
            )
        })
    };
    if let Some((action, reason, seconds)) = confirmation {
        controller.widgets.confirm_action.set_text(&action);
        controller.widgets.confirm_reason.set_text(&reason);
        controller
            .widgets
            .confirm_countdown
            .set_text(&format!("{seconds}s"));
        controller.widgets.confirm_banner.set_visible(true);
    } else {
        controller.widgets.confirm_banner.set_visible(false);
    }
}

fn restore_opacity(controller: &PillController) {
    controller.widgets.window.set_opacity(1.0);
}

fn mark_activity(controller: &PillController) {
    {
        let mut state = controller.state.borrow_mut();
        state.last_activity = Instant::now();
        state.faded = false;
    }
    restore_opacity(controller);
}

fn set_status(controller: &PillController, status: PillStatus) {
    let confirmation_active = {
        let mut state = controller.state.borrow_mut();
        state.last_activity = Instant::now();
        state.faded = false;
        if state.confirmation.is_some() && status != PillStatus::Confirm {
            // Keep the safety banner's status dot amber while the request is
            // active, but remember the status to restore afterwards.
            if let Some(active) = state.confirmation.as_mut() {
                active.previous_status = status;
            }
            true
        } else {
            state.status = status;
            false
        }
    };
    if !confirmation_active {
        render_status(controller);
    }
    restore_opacity(controller);
}

fn set_reply(controller: &PillController, text: String) {
    {
        let mut state = controller.state.borrow_mut();
        state.reply = text;
        state.last_activity = Instant::now();
        state.faded = false;
    }
    render_reply(controller);
    restore_opacity(controller);
}

fn append_reply(controller: &PillController, delta: &str) {
    {
        let mut state = controller.state.borrow_mut();
        state.reply.push_str(delta);
        state.last_activity = Instant::now();
        state.faded = false;
    }
    render_reply(controller);
    restore_opacity(controller);
}

fn set_muted(controller: &PillController, muted: bool) {
    {
        let mut state = controller.state.borrow_mut();
        state.muted = muted;
        state.last_activity = Instant::now();
        state.faded = false;
    }
    render_toggles(controller);
    restore_opacity(controller);
}

fn set_tts_enabled(controller: &PillController, enabled: bool) {
    {
        let mut state = controller.state.borrow_mut();
        state.tts_enabled = enabled;
        state.last_activity = Instant::now();
        state.faded = false;
    }
    render_toggles(controller);
    restore_opacity(controller);
}

fn start_confirmation(
    controller: &PillController,
    prompt: ConfirmPrompt,
    reply_tx: Option<oneshot::Sender<ConfirmDecision>>,
) {
    let now = Instant::now();
    let deadline = now
        .checked_add(Duration::from_secs(prompt.timeout_secs))
        .unwrap_or(now);
    let old_reply_tx = {
        let mut state = controller.state.borrow_mut();
        let old_reply_tx = state
            .confirmation
            .take()
            .and_then(|mut active| active.reply_tx.take());
        let previous_status = if state.status == PillStatus::Confirm {
            PillStatus::Idle
        } else {
            state.status
        };
        state.status = PillStatus::Confirm;
        state.confirmation = Some(ActiveConfirmation {
            prompt,
            reply_tx,
            deadline,
            previous_status,
        });
        state.last_activity = now;
        state.faded = false;
        old_reply_tx
    };
    if let Some(reply_tx) = old_reply_tx {
        // Replacing a pending request must never silently approve it.
        let _ = reply_tx.send(ConfirmDecision::TimedOut);
    }
    render_status(controller);
    render_confirmation(controller);
    restore_opacity(controller);
}

fn resolve_confirmation(controller: &PillController, decision: ConfirmDecision) {
    let reply_tx = {
        let mut state = controller.state.borrow_mut();
        let Some(mut active) = state.confirmation.take() else {
            return;
        };
        let reply_tx = active.reply_tx.take();
        state.status = if active.previous_status == PillStatus::Confirm {
            PillStatus::Idle
        } else {
            active.previous_status
        };
        state.last_activity = Instant::now();
        state.faded = false;
        reply_tx
    };
    if let Some(reply_tx) = reply_tx {
        let _ = reply_tx.send(decision);
    }
    render_status(controller);
    render_confirmation(controller);
    restore_opacity(controller);
}

fn connect_callbacks(controller: &Rc<PillController>) {
    let mic_weak = Rc::downgrade(controller);
    controller.widgets.mic_button.connect_clicked(move |_| {
        let Some(controller) = mic_weak.upgrade() else {
            return;
        };
        let muted = {
            let mut state = controller.state.borrow_mut();
            state.muted = !state.muted;
            state.last_activity = Instant::now();
            state.faded = false;
            state.muted
        };
        render_toggles(&controller);
        restore_opacity(&controller);
        let _ = controller.user_tx.send(PillUserEvent::ToggleMute(muted));
    });

    let tts_weak = Rc::downgrade(controller);
    controller.widgets.tts_button.connect_clicked(move |_| {
        let Some(controller) = tts_weak.upgrade() else {
            return;
        };
        let enabled = {
            let mut state = controller.state.borrow_mut();
            state.tts_enabled = !state.tts_enabled;
            state.last_activity = Instant::now();
            state.faded = false;
            state.tts_enabled
        };
        render_toggles(&controller);
        restore_opacity(&controller);
        let _ = controller.user_tx.send(PillUserEvent::ToggleTts(enabled));
    });

    let stop_weak = Rc::downgrade(controller);
    controller.widgets.stop_button.connect_clicked(move |_| {
        let Some(controller) = stop_weak.upgrade() else {
            return;
        };
        // This is intentionally first: stopping the runtime must not depend
        // on a tokio channel being readable or on any other UI callback.
        controller.kill_switch.trigger("pill_stop_button");
        let _ = controller.user_tx.send(PillAction::Stop);
        mark_activity(&controller);
    });

    let confirm_weak = Rc::downgrade(controller);
    controller.widgets.confirm_button.connect_clicked(move |_| {
        if let Some(controller) = confirm_weak.upgrade() {
            resolve_confirmation(&controller, ConfirmDecision::Approved);
        }
    });

    let deny_weak = Rc::downgrade(controller);
    controller.widgets.deny_button.connect_clicked(move |_| {
        if let Some(controller) = deny_weak.upgrade() {
            resolve_confirmation(&controller, ConfirmDecision::Denied);
        }
    });

    let enter_weak = Rc::downgrade(controller);
    let leave_weak = Rc::downgrade(controller);
    let motion = gtk4::EventControllerMotion::new();
    motion.connect_enter(move |_, _, _| {
        if let Some(controller) = enter_weak.upgrade() {
            {
                let mut state = controller.state.borrow_mut();
                state.hovered = true;
                state.last_activity = Instant::now();
                state.faded = false;
            }
            restore_opacity(&controller);
        }
    });
    motion.connect_leave(move |_| {
        if let Some(controller) = leave_weak.upgrade() {
            {
                let mut state = controller.state.borrow_mut();
                state.hovered = false;
                state.last_activity = Instant::now();
                state.faded = false;
            }
            restore_opacity(&controller);
        }
    });
    controller.widgets.surface.add_controller(motion);

    let close_weak = Rc::downgrade(controller);
    controller.widgets.window.connect_close_request(move |_| {
        if let Some(controller) = close_weak.upgrade() {
            resolve_confirmation(&controller, ConfirmDecision::Denied);
            controller.app.quit();
        }
        glib::Propagation::Proceed
    });
}

fn handle_command(controller: &Rc<PillController>, command: PillCommand) -> bool {
    match command {
        PillCommand::SetStatus(status) => set_status(controller, status),
        PillCommand::SetReplyText(text) => set_reply(controller, text),
        PillCommand::AppendReplyDelta(delta) => append_reply(controller, &delta),
        PillCommand::SetMuted(muted) => set_muted(controller, muted),
        PillCommand::SetTtsEnabled(enabled) => set_tts_enabled(controller, enabled),
        PillCommand::RequestConfirmation { prompt, reply_tx } => {
            start_confirmation(controller, prompt, Some(reply_tx));
        }
        PillCommand::Quit => {
            resolve_confirmation(controller, ConfirmDecision::Denied);
            return true;
        }
    }
    false
}

fn pump_commands(
    controller: &Rc<PillController>,
    rx: &PillUiReceiver,
    idle_fade_secs: u64,
    demo_started: Instant,
    demo_auto_close_secs: Option<u64>,
) -> bool {
    loop {
        match rx.try_recv() {
            Ok(command) => {
                if handle_command(controller, command) {
                    return true;
                }
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                resolve_confirmation(controller, ConfirmDecision::Denied);
                return true;
            }
        }
    }

    let now = Instant::now();
    let timed_out = {
        let state = controller.state.borrow();
        state
            .confirmation
            .as_ref()
            .is_some_and(|active| now >= active.deadline)
    };
    if timed_out {
        resolve_confirmation(controller, ConfirmDecision::TimedOut);
    } else {
        render_confirmation(controller);
    }

    let should_fade = {
        let state = controller.state.borrow();
        state.status == PillStatus::Idle
            && state.confirmation.is_none()
            && !state.hovered
            && now.saturating_duration_since(state.last_activity)
                >= Duration::from_secs(idle_fade_secs)
    };
    if should_fade {
        let should_set = {
            let mut state = controller.state.borrow_mut();
            if state.faded {
                false
            } else {
                state.faded = true;
                true
            }
        };
        if should_set {
            controller.widgets.window.set_opacity(0.55);
        }
    }

    if let Some(seconds) = demo_auto_close_secs {
        if demo_started.elapsed() >= Duration::from_secs(seconds) {
            return true;
        }
    }
    false
}

fn apply_demo(controller: &PillController, demo: &DemoPillState) {
    set_status(controller, demo.status);
    set_reply(controller, demo.reply.clone());
    if let Some(prompt) = demo.confirm_prompt.clone() {
        // Demo confirmations have no async caller. They still require an
        // explicit button and count down to TimedOut like real requests.
        start_confirmation(controller, prompt, None);
    }
}

#[cfg(feature = "layer-shell")]
fn configure_layer_shell(window: &gtk4::ApplicationWindow) -> bool {
    if !gtk4_layer_shell::is_supported() {
        return false;
    }
    gtk4_layer_shell::init_for_window(window);
    gtk4_layer_shell::set_layer(window, gtk4_layer_shell::Layer::Overlay);
    gtk4_layer_shell::set_anchor(window, gtk4_layer_shell::Edge::Top, true);
    gtk4_layer_shell::set_margin(window, gtk4_layer_shell::Edge::Top, 12);
    gtk4_layer_shell::set_keyboard_mode(window, gtk4_layer_shell::KeyboardMode::None);
    true
}

#[cfg(not(feature = "layer-shell"))]
fn configure_layer_shell(_window: &gtk4::ApplicationWindow) -> bool {
    false
}

fn build_controller(
    app: &gtk4::Application,
    rx: PillUiReceiver,
    user_tx: tokio_mpsc::UnboundedSender<PillUserEvent>,
    kill_switch: KillSwitch,
    idle_fade_secs: u64,
    demo_mode: Option<DemoPillState>,
) -> Result<Rc<PillController>, String> {
    let display = gdk::Display::default()
        .ok_or_else(|| "GTK4 could not open a display for the pill".to_owned())?;
    let window_title = format!("hello-computer-pill-{}", std::process::id());
    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .decorated(false)
        .resizable(false)
        .focusable(false)
        .can_focus(false)
        .focus_on_click(false)
        .default_width(380)
        .build();
    window.set_title(Some(&window_title));
    window.set_decorated(false);
    window.set_resizable(false);
    window.set_focusable(false);
    window.set_can_focus(false);
    window.set_focus_on_click(false);
    window.set_default_size(380, -1);
    window.add_css_class("pill-window");

    let layer_shell_active = configure_layer_shell(&window);
    let widgets = build_widgets(&window, &display);
    let controller = Rc::new(PillController {
        app: app.clone(),
        window_title,
        widgets,
        state: RefCell::new(PillState::new()),
        user_tx,
        kill_switch,
    });
    connect_callbacks(&controller);
    render_status(&controller);
    render_toggles(&controller);
    render_confirmation(&controller);
    if let Some(demo) = demo_mode.as_ref() {
        apply_demo(&controller, demo);
    }

    let demo_started = Instant::now();
    let demo_auto_close_secs = demo_mode.as_ref().and_then(|demo| demo.auto_close_secs);
    let pump_controller = Rc::clone(&controller);
    glib::timeout_add_local(Duration::from_millis(25), move || {
        let quit = pump_commands(
            &pump_controller,
            &rx,
            idle_fade_secs,
            demo_started,
            demo_auto_close_secs,
        );
        if quit {
            resolve_confirmation(&pump_controller, ConfirmDecision::Denied);
            pump_controller.app.quit();
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });

    if !layer_shell_active && display.backend().is_x11() {
        // Realize the X11 window before mapping so we can apply EWMH no-focus,
        // notification-type, always-on-top, and top-center hints BEFORE the WM
        // maps it (preventing focus stealing on Openbox/EWMH WMs).
        gtk4::prelude::WidgetExt::realize(&window);
        let _ = position_x11_window(&controller.widgets.window, &controller.window_title);
        window.set_visible(true);
        schedule_x11_position(&controller);
    } else {
        window.present();
    }
    Ok(controller)
}

/// Run the GTK pill main loop.
///
/// The application is started with an empty argument vector deliberately:
/// hello-computer's own CLI flags must not be parsed by GTK.
pub fn run_gtk_pill(
    rx: PillUiReceiver,
    user_tx: tokio_mpsc::UnboundedSender<PillUserEvent>,
    kill_switch: KillSwitch,
    idle_fade_secs: u64,
    demo_mode: Option<DemoPillState>,
) -> Result<(), String> {
    gtk4::init().map_err(|error| format!("GTK4 initialization failed: {error}"))?;
    let app = gtk4::Application::builder()
        .application_id("dev.hellocomputer.pill")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let rx_slot = Rc::new(RefCell::new(Some(rx)));
    let error_slot = Rc::new(RefCell::new(None::<String>));
    let started = Rc::new(Cell::new(false));

    {
        let rx_slot = Rc::clone(&rx_slot);
        let error_slot = Rc::clone(&error_slot);
        let started = Rc::clone(&started);
        app.connect_activate(move |app| {
            if started.get() {
                return;
            }
            let rx = rx_slot.borrow_mut().take();
            let Some(rx) = rx else {
                return;
            };
            started.set(true);
            match build_controller(
                app,
                rx,
                user_tx.clone(),
                kill_switch.clone(),
                idle_fade_secs,
                demo_mode.clone(),
            ) {
                Ok(_controller) => {}
                Err(error) => {
                    *error_slot.borrow_mut() = Some(error);
                    app.quit();
                }
            }
        });
    }

    let _exit_code = app.run_with_args(&[] as &[&str]);
    if let Some(error) = error_slot.borrow_mut().take() {
        return Err(error);
    }
    if !started.get() {
        return Err("GTK pill application did not activate".to_owned());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn x11_window_title(
    connection: &x11rb::rust_connection::RustConnection,
    window: x11rb::protocol::xproto::Window,
) -> Option<String> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};

    let cookie = connection
        .get_property(false, window, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 1024)
        .ok()?;
    let reply = cookie.reply().ok()?;
    if reply.format != 8 || reply.value.is_empty() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&reply.value)
            .trim_end_matches('\0')
            .to_owned(),
    )
}

#[cfg(target_os = "linux")]
fn find_x11_window(
    connection: &x11rb::rust_connection::RustConnection,
    root: x11rb::protocol::xproto::Window,
    title: &str,
    depth: u32,
) -> Option<x11rb::protocol::xproto::Window> {
    use x11rb::protocol::xproto::ConnectionExt as _;

    if depth > 5 {
        return None;
    }
    let tree = match connection.query_tree(root) {
        Ok(cookie) => match cookie.reply() {
            Ok(reply) => reply,
            Err(_) => return None,
        },
        Err(_) => return None,
    };
    for child in &tree.children {
        if x11_window_title(connection, *child).as_deref() == Some(title) {
            return Some(*child);
        }
    }
    for child in tree.children {
        if let Some(found) = find_x11_window(connection, child, title, depth + 1) {
            return Some(found);
        }
    }
    None
}

/// GTK4 has no cross-platform window move API. On X11, find our uniquely
/// titled top-level window through the safe x11rb protocol and ask the WM to
/// place it at the top center. Failure is intentionally non-fatal: the normal
/// undecorated fallback window still works on other window managers.
#[cfg(target_os = "linux")]
fn position_x11_window(window: &gtk4::ApplicationWindow, title: &str) -> bool {
    use x11rb::{
        connection::Connection as _,
        protocol::xproto::{AtomEnum, ConfigureWindowAux, ConnectionExt as _, PropMode},
        wrapper::ConnectionExt as _,
    };

    let display = gtk4::prelude::WidgetExt::display(window);
    if !display.backend().is_x11() {
        return false;
    }
    let Some(surface) = window.native().and_then(|native| native.surface()) else {
        return false;
    };
    let Some(monitor) = display.monitor_at_surface(&surface) else {
        return false;
    };
    let monitor_geometry = monitor.geometry();
    let Ok((connection, screen_number)) = x11rb::connect(None) else {
        return false;
    };
    let Some(screen) = connection.setup().roots.get(screen_number) else {
        return false;
    };
    let Some(candidate) = find_x11_window(&connection, screen.root, title, 0) else {
        return false;
    };

    // Set ICCCM WM_HINTS with InputHint=1 and input=0 (never take keyboard focus).
    let wm_hints: [u32; 9] = [1, 0, 0, 0, 0, 0, 0, 0, 0];
    let _ = connection.change_property32(
        PropMode::REPLACE,
        candidate,
        AtomEnum::WM_HINTS,
        AtomEnum::WM_HINTS,
        &wm_hints,
    );

    let intern = |name: &[u8]| -> Option<u32> {
        connection
            .intern_atom(false, name)
            .ok()?
            .reply()
            .ok()
            .map(|r| r.atom)
    };

    // Set EWMH _NET_WM_USER_TIME = 0 (explicitly instruct EWMH WMs such as
    // Openbox/Mutter/KWin not to focus the window when initially mapped).
    if let Some(user_time) = intern(b"_NET_WM_USER_TIME") {
        let _ = connection.change_property32(
            PropMode::REPLACE,
            candidate,
            user_time,
            AtomEnum::CARDINAL,
            &[0],
        );
    }

    // Set EWMH window type = NOTIFICATION and state = ABOVE + SKIP_TASKBAR + SKIP_PAGER + STICKY.
    if let (Some(wm_type), Some(notif_type)) = (
        intern(b"_NET_WM_WINDOW_TYPE"),
        intern(b"_NET_WM_WINDOW_TYPE_NOTIFICATION"),
    ) {
        let _ = connection.change_property32(
            PropMode::REPLACE,
            candidate,
            wm_type,
            AtomEnum::ATOM,
            &[notif_type],
        );
    }
    if let Some(wm_state) = intern(b"_NET_WM_STATE") {
        let states: Vec<u32> = [
            b"_NET_WM_STATE_ABOVE".as_slice(),
            b"_NET_WM_STATE_SKIP_TASKBAR".as_slice(),
            b"_NET_WM_STATE_SKIP_PAGER".as_slice(),
            b"_NET_WM_STATE_STICKY".as_slice(),
        ]
        .into_iter()
        .filter_map(intern)
        .collect();
        if !states.is_empty() {
            let _ = connection.change_property32(
                PropMode::REPLACE,
                candidate,
                wm_state,
                AtomEnum::ATOM,
                &states,
            );
        }
    }

    let width = match connection.get_geometry(candidate) {
        Ok(cookie) => cookie
            .reply()
            .map(|reply| i32::from(reply.width))
            .unwrap_or(420),
        Err(_) => 420,
    };
    let x =
        (monitor_geometry.x() + (monitor_geometry.width() - width) / 2).max(monitor_geometry.x());
    let y = monitor_geometry.y() + 12;
    let aux = ConfigureWindowAux::new().x(x).y(y);
    let configured = match connection.configure_window(candidate, &aux) {
        Ok(cookie) => {
            let _ = cookie.check();
            let _ = connection.flush();
            true
        }
        Err(_) => false,
    };
    configured
}

#[cfg(not(target_os = "linux"))]
fn position_x11_window(_window: &gtk4::ApplicationWindow, _title: &str) -> bool {
    false
}

fn schedule_x11_position(controller: &Rc<PillController>) {
    let weak = Rc::downgrade(controller);
    let attempts = Rc::new(Cell::new(0_u32));
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let Some(controller) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let attempt = attempts.get();
        attempts.set(attempt.saturating_add(1));
        if position_x11_window(&controller.widgets.window, &controller.window_title) || attempt >= 7
        {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_dot_colors_and_classes_cover_every_state() {
        let cases = [
            (PillStatus::Idle, "#6b7280", "pill-status-idle"),
            (PillStatus::Listening, "#22c55e", "pill-status-listening"),
            (PillStatus::Acting, "#3b82f6", "pill-status-acting"),
            (PillStatus::Confirm, "#f59e0b", "pill-status-confirm"),
            (PillStatus::Error, "#ef4444", "pill-status-error"),
        ];
        for (status, color, class) in cases {
            assert_eq!(status_color(status), color);
            assert_eq!(status_css_class(status), class);
        }
    }

    #[tokio::test]
    async fn handle_queues_display_commands_without_gtk() {
        let (handle, rx, _user_rx) = create_pill_channel();
        handle.set_status(PillStatus::Listening).await;
        handle.set_reply_text("Building".to_owned()).await;
        handle.append_reply_delta(" done").await;
        handle.set_muted(true).await;
        handle.set_tts_enabled(true).await;

        assert!(matches!(
            rx.try_recv(),
            Ok(PillCommand::SetStatus(PillStatus::Listening))
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(PillCommand::SetReplyText(text)) if text == "Building"
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(PillCommand::AppendReplyDelta(delta)) if delta == " done"
        ));
        assert!(matches!(rx.try_recv(), Ok(PillCommand::SetMuted(true))));
        assert!(matches!(
            rx.try_recv(),
            Ok(PillCommand::SetTtsEnabled(true))
        ));
    }

    #[tokio::test]
    async fn confirmation_decision_crosses_oneshot_without_gtk() {
        let (handle, rx, _user_rx) = create_pill_channel();
        let request = tokio::spawn(async move {
            handle
                .request_confirmation(ConfirmPrompt {
                    action_summary: "Delete account".to_owned(),
                    reason: "destructive action".to_owned(),
                    timeout_secs: 5,
                })
                .await
        });
        let command = tokio::task::spawn_blocking(move || rx.recv())
            .await
            .unwrap()
            .unwrap();
        match command {
            PillCommand::RequestConfirmation { reply_tx, .. } => {
                reply_tx.send(ConfirmDecision::Approved).unwrap();
            }
            other => panic!("unexpected command: {other:?}"),
        }
        assert_eq!(request.await.unwrap(), ConfirmDecision::Approved);
    }

    #[tokio::test]
    async fn confirmation_times_out_without_a_gtk_loop() {
        let (handle, _rx, _user_rx) = create_pill_channel();
        let decision = handle
            .request_confirmation(ConfirmPrompt {
                action_summary: "Delete account".to_owned(),
                reason: "destructive action".to_owned(),
                timeout_secs: 0,
            })
            .await;
        assert_eq!(decision, ConfirmDecision::TimedOut);
    }
}
