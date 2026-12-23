//! hello-computer-ui: a silent GTK4 pill that shows what the agent is doing.
//! See docs/ARCHITECTURE.md, "Service and clients".

mod client;
mod drawer;
mod model;
mod pill;

use gtk4 as gtk;
use std::{
    cell::{Cell, RefCell},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    rc::Rc,
    time::Duration,
};

use agent_types::session::{ClientMessage, SessionCommand};
use gtk::{gdk, gio, glib, prelude::*};

/// The whole sheet, loaded once. Light and dark palettes live side by side
/// and the root box picks one with a class.
const CSS: &str = include_str!("style.css");

fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let app = gtk::Application::new(
        Some("org.hello_computer.ui"),
        gio::ApplicationFlags::NON_UNIQUE,
    );
    app.connect_activate(run);
    app.run().into()
}

#[derive(PartialEq, Eq)]
enum Theme {
    Light,
    Dark,
}

/// The system light/dark setting, with `HELLO_UI_THEME` as a plain override
/// so screenshots can ask for either without touching portal settings.
fn theme() -> Theme {
    if let Ok(value) = std::env::var("HELLO_UI_THEME") {
        return if value == "dark" {
            Theme::Dark
        } else {
            Theme::Light
        };
    }
    if gnome_setting("org.gnome.desktop.interface")
        .is_some_and(|settings| settings.string("color-scheme").contains("dark"))
    {
        return Theme::Dark;
    }
    Theme::Light
}

fn reduced_motion() -> bool {
    let Some(settings) = gnome_setting("org.gnome.desktop.a11y.interface") else {
        return false;
    };
    // Older schemas store a boolean, newer ones the string "no-preference"
    // / "reduce" / "more". A typed read of the wrong type would assert
    // inside GLib, so take the raw variant and look at it.
    let value = settings.value("reduced-motion");
    if let Some(flag) = value.get::<bool>() {
        return flag;
    }
    if let Some(text) = value.str() {
        return text.starts_with("reduce");
    }
    false
}

fn gnome_setting(schema_id: &str) -> Option<gio::Settings> {
    let source = gio::SettingsSchemaSource::default()?;
    let schema = source.lookup(schema_id, true)?;
    Some(gio::Settings::new_full(
        &schema,
        None::<&gio::SettingsBackend>,
        None::<&str>,
    ))
}

/// The socket rule, same as the service's: a private runtime directory or
/// an explicit path, never a world-readable /tmp fallback.
fn resolve_socket(get: impl Fn(&str) -> Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = get("HELLO_COMPUTER_SOCKET") {
        if path.as_os_str().is_empty() {
            return Err(
                "HELLO_COMPUTER_SOCKET is set but empty; unset it or give it a path.".to_string(),
            );
        }
        return Ok(path);
    }
    match get("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.as_os_str().is_empty() => Ok(dir.join("hello-computer.sock")),
        _ => Err(
            "XDG_RUNTIME_DIR is not set, so there is no private place for the socket.              This program never falls back to /tmp. Log in to a desktop session, or              set XDG_RUNTIME_DIR (or HELLO_COMPUTER_SOCKET), then try again."
                .to_string(),
        ),
    }
}

fn socket_path() -> Result<PathBuf, String> {
    resolve_socket(|name| std::env::var_os(name).map(PathBuf::from))
}

fn socket_alive(path: &Path) -> bool {
    UnixStream::connect(path).is_ok()
}

fn find_agent() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join("agent");
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    let exe = std::env::current_exe().ok()?;
    let next_to = exe.parent()?.join("agent");
    is_executable(&next_to).then_some(next_to)
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Makes sure the service will come up. Returns the child process (kept so
/// it is reaped when the UI exits) and the notice to show meanwhile.
fn ensure_service(path: &Path) -> (Option<Child>, Option<String>) {
    if socket_alive(path) {
        return (None, None);
    }
    match find_agent() {
        None => (
            None,
            Some(
                "Could not start the agent service: no `agent` program was found on your PATH or next to this one."
                    .into(),
            ),
        ),
        Some(program) => match Command::new(program)
            .arg("serve")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => (Some(child), Some("Starting...".into())),
            Err(error) => (
                None,
                Some(format!(
                    "Could not start the agent service ({error}). Put `agent` on your PATH or next to this program."
                )),
            ),
        },
    }
}

/// Sends commands for the widget callbacks and reports the ones the socket
/// could not take, so a lost Cancel or confirmation never passes silently.
#[derive(Clone)]
struct Send(Option<client::CmdOut>, Rc<RefCell<Option<Ui>>>);

impl Send {
    /// Sends one command. Returns whether the service took it; a command
    /// the socket could not take is reported on the pill while it is fresh.
    fn send(&self, message: ClientMessage) -> bool {
        if self.0.as_ref().is_some_and(|out| out.send(message).is_ok()) {
            return true;
        }
        note_unsent(&self.1);
        false
    }
}

/// Says on the pill that a command never left the window, for four seconds.
fn note_unsent(cell: &Rc<RefCell<Option<Ui>>>) {
    let mut guard = cell.borrow_mut();
    let Some(ui) = guard.as_mut() else {
        return;
    };
    ui.failure = Some("Not connected, that wasn't sent".to_string());
    if let Some(timer) = ui.failure_timer.take() {
        timer.remove();
    }
    let cell = Rc::clone(cell);
    ui.failure_timer = Some(glib::timeout_add_local(Duration::from_secs(4), move || {
        let mut guard = cell.borrow_mut();
        let Some(ui) = guard.as_mut() else {
            return glib::ControlFlow::Break;
        };
        ui.failure = None;
        ui.failure_timer = None;
        ui.render();
        glib::ControlFlow::Break
    }));
    ui.render();
}

/// Everything the window shows, plus the pieces of state the window keeps
/// between redraws.
struct Ui {
    state: model::UiState,
    /// The whole sheet: pill, bars and drawer in one vertical box.
    root: gtk::Box,
    /// The window: its surface renders the snapshot in `capture_sheet`.
    window: gtk::ApplicationWindow,
    pill: pill::Pill,
    drawer: drawer::Drawer,
    confirm: drawer::ConfirmBar,
    question: drawer::QuestionBar,
    /// Kept so the spawned service is reaped when the UI exits.
    #[allow(dead_code)]
    service: Option<Child>,
    pulse: Option<glib::SourceId>,
    pulsing: bool,
    reduced_motion: bool,
    /// "Not connected, that wasn't sent", shown while it is fresh.
    failure: Option<String>,
    failure_timer: Option<glib::SourceId>,
}

impl Ui {
    #[allow(clippy::too_many_arguments)] // the parts of the window, one each
    fn new(
        root: gtk::Box,
        window: gtk::ApplicationWindow,
        pill: pill::Pill,
        drawer: drawer::Drawer,
        confirm: drawer::ConfirmBar,
        question: drawer::QuestionBar,
        service: Option<Child>,
        notice: Option<String>,
        reduced_motion: bool,
    ) -> Ui {
        let mut state = model::UiState::new();
        state.notice = notice;
        Ui {
            state,
            root,
            window,
            pill,
            drawer,
            confirm,
            question,
            service,
            pulse: None,
            pulsing: false,
            reduced_motion,
            failure: None,
            failure_timer: None,
        }
    }

    /// Applies the current state to every widget.
    fn render(&mut self) {
        let state = &self.state;

        let dot_class = match state.dot() {
            model::Dot::Idle => "dot-idle",
            model::Dot::Running => "dot-running",
            model::Dot::Paused => "dot-paused",
            model::Dot::Waiting => "dot-waiting",
            model::Dot::Done => "dot-done",
            model::Dot::Failed => "dot-failed",
            model::Dot::Cancelled => "dot-cancelled",
        };
        self.pill.dot.set_css_classes(&["dot", dot_class]);
        let text = state.dot_text();
        // The text form travels with the dot as a tooltip and an accessible
        // label, so the state is never colour alone.
        self.pill.dot.set_tooltip_text(Some(text));
        self.pill
            .dot
            .update_property(&[gtk::accessible::Property::Label(text)]);
        self.pill
            .stop
            .update_property(&[gtk::accessible::Property::Label("Stop the run")]);
        // While the voice session opens the button says it is connecting, so
        // the state is never shown as a plain "on" microphone.
        let mic_label = if state.mic_connecting {
            "Connecting to voice…"
        } else {
            "Microphone"
        };
        self.pill.mic.set_tooltip_text(Some(mic_label));
        self.pill
            .mic
            .update_property(&[gtk::accessible::Property::Label(mic_label)]);

        let mut classes = vec!["pill-entry"];
        if state.dot() == model::Dot::Failed {
            classes.push("result-failed");
        } else if state.dot() == model::Dot::Done {
            classes.push("result-finished");
        }
        self.pill.entry.set_css_classes(&classes);

        // A command the socket could not take outranks every other notice:
        // the user needs to know it never left the window.
        let placeholder = self
            .failure
            .clone()
            .or_else(|| state.notice.clone())
            .unwrap_or_else(|| state.entry_placeholder().to_string());
        self.pill.entry.set_placeholder_text(Some(&placeholder));

        self.pill.mic.set_visible(state.mic_available);
        // The button stays active while connecting, so a click toggles it off
        // and cancels the attempt; the dimmed class keeps it from looking like
        // the plain "on" microphone.
        self.pill.mic.set_active(state.mic_on);
        let mut mic_classes: Vec<&str> = vec![];
        if state.mic_connecting {
            mic_classes.push("mic-connecting");
        }
        self.pill.mic.set_css_classes(&mic_classes);
        self.pill.stop.set_visible(state.run_active());

        match state.question() {
            Some(question) => self.question.show(question),
            None => self.question.hide(),
        }
        match state.confirm_question() {
            Some(question) => {
                if self.confirm.show(question) {
                    // Focus starts on "Don't do it": the safe answer first.
                    self.confirm.focus_no();
                }
            }
            None => self.confirm.hide(),
        }

        self.drawer.render(state);
        if self.drawer.is_open() {
            self.pill.chevron.set_icon_name("pan-up-symbolic");
            self.pill.chevron.set_tooltip_text(Some("Hide steps"));
            self.pill
                .chevron
                .update_property(&[gtk::accessible::Property::Label("Hide steps")]);
        } else {
            self.pill.chevron.set_icon_name("pan-down-symbolic");
            self.pill.chevron.set_tooltip_text(Some("Show steps"));
            self.pill
                .chevron
                .update_property(&[gtk::accessible::Property::Label("Show steps")]);
        }

        self.update_pulse();
    }

    /// The gentle pulse of the running dot, off when the system prefers
    /// reduced motion.
    fn update_pulse(&mut self) {
        let want = self.state.dot() == model::Dot::Running && !self.reduced_motion;
        if want == self.pulsing {
            return;
        }
        self.pulsing = want;
        if want {
            let dot = self.pill.dot.clone();
            let beats = Rc::new(Cell::new(0u32));
            let counter = Rc::clone(&beats);
            let source = glib::timeout_add_local(Duration::from_millis(120), move || {
                let beat = counter.get();
                counter.set(beat + 1);
                // A slow breath between 60% and 100% opacity.
                dot.set_opacity(0.8 + 0.2 * ((beat as f64) * 0.35).sin());
                glib::ControlFlow::Continue
            });
            self.pulse = Some(source);
        } else if let Some(source) = self.pulse.take() {
            source.remove();
            self.pill.dot.set_opacity(1.0);
        }
    }
}

fn run(app: &gtk::Application) {
    let Some(display) = gdk::Display::default() else {
        eprintln!("hello-computer-ui needs a display.");
        app.quit();
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_data(CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let socket = socket_path();
    let (service, notice) = match &socket {
        Ok(path) => ensure_service(path),
        Err(message) => (None, Some(message.clone())),
    };
    let client = socket.ok().map(client::Client::connect);

    let window = gtk::ApplicationWindow::new(app);
    window.set_title(Some("hello-computer"));
    window.set_decorated(false);
    window.set_resizable(false);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    root.add_css_class(if theme() == Theme::Dark {
        "hc-dark"
    } else {
        "hc-light"
    });
    window.set_child(Some(&root));

    // The UI lives behind a RefCell so widget callbacks can reach it.
    let ui_cell: Rc<RefCell<Option<Ui>>> = Rc::new(RefCell::new(None));
    let sender = Send(
        client.as_ref().map(|client| client.out.clone()),
        Rc::clone(&ui_cell),
    );

    let question = drawer::build_question();
    let pill = pill::build(&window);
    let confirm = drawer::build_confirm();
    let drawer = drawer::build();

    drawer.set_on_select({
        let cell = Rc::clone(&ui_cell);
        move |index| {
            if let Some(ui) = cell.borrow_mut().as_mut() {
                ui.state.select(index);
                ui.render();
            }
        }
    });

    wire_confirm(&confirm, &ui_cell, &sender);

    let ui = Ui::new(
        root.clone(),
        window.clone(),
        pill,
        drawer,
        confirm,
        question,
        service,
        notice,
        reduced_motion(),
    );
    root.append(&ui.question.root);
    root.append(&ui.pill.root);
    root.append(&ui.confirm.root);
    root.append(&ui.drawer.root);
    *ui_cell.borrow_mut() = Some(ui);
    if let Some(ui) = ui_cell.borrow_mut().as_mut() {
        ui.render();
    }

    wire_signals(&window, &ui_cell, &sender);
    run_script(&ui_cell);

    // Messages from the socket threads arrive through the async channel.
    let future_cell = Rc::clone(&ui_cell);
    if let Some(client) = client {
        let mut receiver = client.receiver;
        glib::spawn_future_local(async move {
            while let Some(inbound) = (&mut receiver).await {
                if let Some(ui) = future_cell.borrow_mut().as_mut() {
                    match inbound {
                        client::Inbound::Message(message) => {
                            ui.state.apply(&message);
                            ui.render();
                        }
                        client::Inbound::Connected => {
                            ui.state.notice = None;
                            ui.render();
                        }
                        client::Inbound::Disconnected => {
                            if ui.state.notice.is_none() {
                                ui.state.notice = Some("Connecting to the agent service...".into());
                            }
                            ui.render();
                        }
                        client::Inbound::Unsent => note_unsent(&future_cell),
                    }
                }
            }
        });
    }

    window.present();
}

/// Wires the confirm buttons. A click only answers while the question the
/// bar shows is still the question the service is asking, so a click can
/// never approve an older question from an older run.
fn wire_confirm(confirm: &drawer::ConfirmBar, cell: &Rc<RefCell<Option<Ui>>>, sender: &Send) {
    for (button, approved) in [(confirm.no.clone(), false), (confirm.yes.clone(), true)] {
        let (cell, sender) = (Rc::clone(cell), sender.clone());
        button.connect_clicked(move |_| {
            let tied = cell.borrow().as_ref().is_some_and(|ui| {
                let (Some(shown), Some(current)) =
                    (ui.confirm.shown_question(), ui.state.confirm_question())
                else {
                    return false;
                };
                shown == current
            });
            if tied {
                sender.send(ClientMessage::Command(SessionCommand::Confirm { approved }));
            }
        });
    }
}

fn wire_signals(window: &gtk::ApplicationWindow, ui_cell: &Rc<RefCell<Option<Ui>>>, sender: &Send) {
    // Enter sends `correct` during a run and `start` otherwise.
    let entry = ui_cell.borrow().as_ref().map(|ui| ui.pill.entry.clone());
    if let Some(entry) = entry {
        let sender = sender.clone();
        let cell = Rc::clone(ui_cell);
        entry.connect_activate(move |entry| {
            let text = entry.text().as_str().trim().to_string();
            let message = cell
                .borrow()
                .as_ref()
                .and_then(|ui| ui.state.entry_message(&text));
            if let Some(message) = message
                && sender.send(message)
            {
                entry.set_text("");
            }
        });
    }

    let mic = ui_cell.borrow().as_ref().map(|ui| ui.pill.mic.clone());
    if let Some(mic) = mic {
        let sender = sender.clone();
        let cell = Rc::clone(ui_cell);
        mic.connect_toggled(move |mic| {
            let on = mic.is_active();
            let changed = cell
                .borrow()
                .as_ref()
                .is_none_or(|ui| ui.state.mic_on != on);
            if changed {
                sender.send(model::microphone_message(on));
            }
        });
    }

    let stop = ui_cell.borrow().as_ref().map(|ui| ui.pill.stop.clone());
    if let Some(stop) = stop {
        let sender = sender.clone();
        stop.connect_clicked(move |_| {
            sender.send(ClientMessage::Command(SessionCommand::Cancel));
        });
    }

    let chevron = ui_cell.borrow().as_ref().map(|ui| ui.pill.chevron.clone());
    if let Some(chevron) = chevron {
        let cell = Rc::clone(ui_cell);
        chevron.connect_clicked(move |_| {
            if let Some(ui) = cell.borrow_mut().as_mut() {
                ui.drawer.toggle();
                ui.render();
            }
        });
    }

    // Escape answers a confirmation with "no" and closes the drawer.
    // Ctrl+. stops the run from anywhere.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let period = gdk::Key::from_name("period");
    let cell = Rc::clone(ui_cell);
    let sender = sender.clone();
    keys.connect_key_pressed(move |_keys, keyval, _code, modifiers| {
        if keyval == gdk::Key::Escape {
            let (confirm_visible, drawer_open) = cell
                .borrow()
                .as_ref()
                .map(|ui| (ui.confirm.is_visible(), ui.drawer.is_open()))
                .unwrap_or((false, false));
            if confirm_visible {
                let tied = cell.borrow().as_ref().is_some_and(|ui| {
                    let (Some(shown), Some(current)) =
                        (ui.confirm.shown_question(), ui.state.confirm_question())
                    else {
                        return false;
                    };
                    shown == current
                });
                if tied {
                    sender.send(ClientMessage::Command(SessionCommand::Confirm {
                        approved: false,
                    }));
                }
                return glib::Propagation::Stop;
            }
            if drawer_open {
                if let Some(ui) = cell.borrow_mut().as_mut() {
                    ui.drawer.toggle();
                    ui.render();
                }
                return glib::Propagation::Stop;
            }
        }
        if Some(keyval) == period && modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
            let active = cell
                .borrow()
                .as_ref()
                .is_some_and(|ui| ui.state.run_active());
            if active {
                sender.send(ClientMessage::Command(SessionCommand::Cancel));
                return glib::Propagation::Stop;
            }
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
}

/// Renders the whole sheet into a PNG with GTK itself. The sandbox container
/// has no working shell screenshot in GNOME 51, and the window is the thing
/// under review anyway, so the UI takes its own portrait over a flat
/// desktop-coloured backdrop.
/// Takes the portrait once the window is mapped; a shot fired before the
/// first allocation would write nothing, so it retries a few times.
fn shot_when_mapped(
    cell: Rc<RefCell<Option<Ui>>>,
    root: gtk::Box,
    window: gtk::ApplicationWindow,
    path: String,
    attempt: u32,
) {
    let taken = cell.borrow().is_some() && capture_sheet(&root, &window, Path::new(&path));
    if !taken && attempt < 10 {
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            shot_when_mapped(
                Rc::clone(&cell),
                root.clone(),
                window.clone(),
                path.clone(),
                attempt + 1,
            );
        });
    }
}

fn capture_sheet(
    widget: &impl IsA<gtk::Widget>,
    window: &gtk::ApplicationWindow,
    path: &Path,
) -> bool {
    let widget = widget.upcast_ref::<gtk::Widget>();
    let (width, height) = (widget.width(), widget.height());
    if width <= 0 || height <= 0 {
        return false;
    }
    // The sheet is snapshotted through its parent, which is what the C
    // API requires: the child's parent must be the widget taking the
    // snapshot.
    let snapshot = gtk::Snapshot::new();
    window.snapshot_child(widget, &snapshot);
    let Some(scene) = snapshot.to_node() else {
        return false;
    };
    let bounds = gtk::graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
    let backdrop = match theme() {
        Theme::Light => (0.84, 0.85, 0.86),
        Theme::Dark => (0.15, 0.16, 0.18),
    };
    let fill = gtk::gsk::ColorNode::new(
        &gtk::gdk::RGBA::new(backdrop.0, backdrop.1, backdrop.2, 1.0),
        &bounds,
    );
    let nodes = [fill.upcast_ref().clone(), scene];
    let scene = gtk::gsk::ContainerNode::new(&nodes);
    let Some(surface) = window.surface() else {
        return false;
    };
    let Some(renderer) = gtk::gsk::Renderer::for_surface(&surface) else {
        return false;
    };
    let texture = renderer.render_texture(&scene, Some(&bounds));
    if texture.save_to_png(path).is_err() {
        eprintln!("hello-computer-ui: could not write {}", path.display());
        return false;
    }
    true
}

/// Drives the window itself for the screenshot script. `HELLO_UI_ACTIONS`
/// is a semicolon-separated list of `type:<text>`, `submit`, `drawer`,
/// `yes`, `no`, `stop` and `+<ms>` pauses between them; the sandbox
/// container has no xdotool, so the window plays its own part.
fn run_script(cell: &Rc<RefCell<Option<Ui>>>) {
    let Ok(script) = std::env::var("HELLO_UI_ACTIONS") else {
        return;
    };
    let mut at = 0u64;
    for action in script
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let due = at;
        at += action
            .strip_prefix('+')
            .and_then(|ms| ms.parse::<u64>().ok())
            .unwrap_or(0);
        let (cell, action) = (Rc::clone(cell), action.to_string());
        glib::timeout_add_local_once(Duration::from_millis(due), move || {
            let mut guard = cell.borrow_mut();
            let Some(ui) = guard.as_mut() else {
                return;
            };
            if let Some(text) = action.strip_prefix("type:") {
                ui.pill.entry.set_text(text);
                return;
            }
            // Emitting a signal re-enters the callbacks that borrow the
            // cell, so the widget is cloned and the borrow released first.
            let entry = ui.pill.entry.clone();
            let yes = ui.confirm.yes.clone();
            let no = ui.confirm.no.clone();
            let stop = ui.pill.stop.clone();
            let root = ui.root.clone();
            let window = ui.window.clone();
            drop(guard);
            match action.as_str() {
                "submit" => {
                    // The entry's activate signal, not the widget-level
                    // `activate` method: same effect as pressing Enter.
                    entry.emit_by_name::<()>("activate", &[]);
                }
                "drawer" => {
                    let mut drawer_guard = cell.borrow_mut();
                    let Some(ui) = drawer_guard.as_mut() else {
                        return;
                    };
                    ui.drawer.toggle();
                    ui.render();
                }
                "yes" => yes.emit_clicked(),
                "no" => no.emit_clicked(),
                "stop" => stop.emit_clicked(),
                "shot" => {
                    if let Ok(path) = std::env::var("HELLO_UI_SHOT") {
                        let root = root.clone();
                        let window = window.clone();
                        shot_when_mapped(Rc::clone(&cell), root, window, path, 0);
                    }
                }
                _ => {}
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_socket;
    use std::path::PathBuf;

    #[test]
    fn the_socket_path_prefers_the_explicit_variable_over_the_runtime_dir() {
        let env = |name: &str| match name {
            "HELLO_COMPUTER_SOCKET" => Some(PathBuf::from("/run/user/1/hello.sock")),
            "XDG_RUNTIME_DIR" => Some(PathBuf::from("/run/user/1")),
            _ => None,
        };
        assert_eq!(
            resolve_socket(env).expect("explicit path"),
            PathBuf::from("/run/user/1/hello.sock")
        );
    }

    #[test]
    fn the_socket_path_uses_the_runtime_dir_when_nothing_else_is_set() {
        let env = |name: &str| match name {
            "XDG_RUNTIME_DIR" => Some(PathBuf::from("/run/user/1")),
            _ => None,
        };
        assert_eq!(
            resolve_socket(env).expect("runtime dir"),
            PathBuf::from("/run/user/1/hello-computer.sock")
        );
    }

    #[test]
    fn without_either_variable_there_is_no_socket_and_no_tmp_fallback() {
        let env = |_name: &str| None;
        let error = resolve_socket(env).expect_err("no private place");
        assert!(error.contains("XDG_RUNTIME_DIR"), "plain sentence: {error}");
        assert!(!error.contains("/tmp/"), "no /tmp fallback: {error}");
    }

    #[test]
    fn an_empty_explicit_path_is_an_error_too() {
        let env = |name: &str| match name {
            "HELLO_COMPUTER_SOCKET" => Some(PathBuf::from("")),
            _ => None,
        };
        assert!(resolve_socket(env).is_err(), "empty path must not pass");
    }
}
