//! What hangs off the pill: the step drawer, the confirm bar and the
//! `needs_user` question bar. `main.rs` wires the signals.

use gtk4 as gtk;
use std::{cell::RefCell, rc::Rc};

use gtk::{Align, glib, prelude::*};

use crate::model::{Step, UiState};

/// The list cap in px: summary row plus this keeps the open drawer at or
/// under the 420 px the task asks for.
const LIST_CAP: i32 = 388;

/// Whether the list should chase the newest step.
#[derive(Default)]
struct Follow {
    following: bool,
    /// The last value we set ourselves, so a user scroll can be told apart.
    last_programmatic: f64,
}

type SelectCallback = Rc<RefCell<Option<Rc<dyn Fn(usize)>>>>;

pub struct Drawer {
    pub root: gtk::Box,
    summary: gtk::Label,
    list: gtk::Box,
    scrolled: gtk::ScrolledWindow,
    detail: gtk::Label,
    follow: Rc<RefCell<Follow>>,
    on_select: SelectCallback,
    shown: usize,
}

/// Builds the drawer. The list grows with its content, capped so the open
/// window stays at the 52 px pill + 8 px gap + 420 px drawer the task asks
/// for; a short run never leaves an empty half behind.
pub fn build() -> Drawer {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.add_css_class("drawer");
    root.set_size_request(560, -1);
    root.set_visible(false);

    // The top row: the run's goal while it goes, its result once it ends.
    let summary = gtk::Label::new(None);
    summary.add_css_class("summary");
    summary.set_xalign(0.0);
    summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
    summary.set_visible(false);
    root.append(&summary);

    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    // The list grows with its content up to LIST_CAP; the request is set
    // from measured content in `render`, so a short run never leaves an
    // empty half behind and the window follows the content.
    let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    list.set_margin_top(8);
    list.set_margin_bottom(8);
    scrolled.set_child(Some(&list));
    root.append(&scrolled);

    let detail = gtk::Label::new(None);
    detail.add_css_class("dim");
    detail.set_wrap(true);
    detail.set_wrap_mode(gtk::pango::WrapMode::Word);
    detail.set_xalign(0.0);
    detail.set_visible(false);
    detail.set_margin_start(14);
    detail.set_margin_end(14);
    detail.set_margin_bottom(10);
    root.append(&detail);

    let follow = Rc::new(RefCell::new(Follow {
        following: true,
        last_programmatic: 0.0,
    }));
    let adjustment = scrolled.vadjustment();
    let tracker = Rc::clone(&follow);
    adjustment.connect_value_changed(move |adjustment| {
        let mut tracker = tracker.borrow_mut();
        if (adjustment.value() - tracker.last_programmatic).abs() > 1.0 {
            // A scroll the user made: chase the end again only at the bottom.
            tracker.following =
                adjustment.value() + adjustment.page_size() >= adjustment.upper() - 2.0;
        }
    });

    Drawer {
        root,
        summary,
        list,
        scrolled,
        detail,
        follow,
        on_select: Rc::new(RefCell::new(None)),
        shown: 0,
    }
}

impl Drawer {
    /// Called by `main.rs` once the UI exists, so a row click can update the
    /// model and redraw.
    pub fn set_on_select(&self, callback: impl Fn(usize) + 'static) {
        *self.on_select.borrow_mut() = Some(Rc::new(callback));
    }

    pub fn is_open(&self) -> bool {
        self.root.is_visible()
    }

    /// Shows or hides the drawer. Returns the new state.
    pub fn toggle(&self) -> bool {
        let open = !self.root.is_visible();
        self.root.set_visible(open);
        if open {
            self.scroll_to_end();
        }
        open
    }

    /// Adds rows for new steps, clears them for a new run, refreshes the
    /// summary and detail panels and follows the end when allowed.
    pub fn render(&mut self, state: &UiState) {
        match state.summary() {
            Some(text) => {
                self.summary.set_label(&text);
                self.summary.set_tooltip_text(Some(&text));
                self.summary.set_visible(true);
            }
            None => self.summary.set_visible(false),
        }

        if state.steps.len() < self.shown {
            self.clear_rows();
        }
        for (offset, step) in state.steps[self.shown..].iter().enumerate() {
            let index = self.shown + offset;
            let row = step_row(step, index, &self.on_select);
            self.list.append(&row);
        }
        self.shown = state.steps.len();

        let mut child = self.list.first_child();
        let mut index = 0;
        while let Some(widget) = child {
            let mut classes = vec!["step-row"];
            if state.steps.get(index).is_some_and(|step| step.warn) {
                classes.push("step-warn");
            }
            if state.selected == Some(index) {
                classes.push("step-selected");
            }
            widget.set_css_classes(&classes);
            index += 1;
            child = widget.next_sibling();
        }

        // Grow the drawer with its content, capped so the open window
        // stays at the 420 px drawer the task asks for.
        let (_, natural, _, _) = self.list.measure(gtk::Orientation::Vertical, -1);
        self.scrolled.set_size_request(-1, natural.min(LIST_CAP));

        match state.selected.and_then(|index| state.steps.get(index)) {
            Some(step) => {
                self.detail.set_label(&detail_text(step));
                self.detail.set_visible(true);
            }
            None => self.detail.set_visible(false),
        }

        if self.root.is_visible() && self.follow.borrow().following {
            self.scroll_to_end();
        }
    }

    fn clear_rows(&mut self) {
        let mut child = self.list.first_child();
        while let Some(widget) = child {
            let next = widget.next_sibling();
            self.list.remove(&widget);
            child = next;
        }
        self.shown = 0;
        self.follow.borrow_mut().following = true;
    }

    fn scroll_to_end(&self) {
        let adjustment = self.scrolled.vadjustment();
        let upper = adjustment.upper();
        self.follow.borrow_mut().last_programmatic = upper;
        adjustment.set_value(upper);
    }
}

/// One step row: tick number, action in words, time taken, and the dim
/// `seen` line under them.
fn step_row(step: &Step, index: usize, on_select: &SelectCallback) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("step-row");
    if step.warn {
        button.add_css_class("step-warn");
    }
    button.set_margin_start(6);
    button.set_margin_end(6);
    button.set_tooltip_text(Some(&step.detail));

    let grid = gtk::Grid::new();
    grid.set_column_spacing(8);
    grid.set_row_spacing(2);

    let tick = gtk::Label::new(Some(&format!("{:>3}", step.tick)));
    tick.add_css_class("dim");
    tick.add_css_class("mono");
    tick.set_xalign(0.0);

    let text = gtk::Label::new(Some(&step.text));
    text.set_hexpand(true);
    text.set_xalign(0.0);
    text.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let took = match step.took_ms {
        Some(ms) => format!("{ms} ms"),
        None => String::new(),
    };
    let took = gtk::Label::new(Some(&took));
    took.add_css_class("dim");
    took.set_xalign(1.0);

    grid.attach(&tick, 0, 0, 1, 1);
    grid.attach(&text, 1, 0, 1, 1);
    grid.attach(&took, 2, 0, 1, 1);

    if let Some(seen) = &step.seen {
        let seen = gtk::Label::new(Some(seen));
        seen.add_css_class("dim");
        seen.set_hexpand(true);
        seen.set_xalign(0.0);
        seen.set_ellipsize(gtk::pango::EllipsizeMode::End);
        grid.attach(&seen, 1, 1, 2, 1);
    }

    button.set_child(Some(&grid));
    if let Some(callback) = on_select.borrow().clone() {
        button.connect_clicked(move |_| callback(index));
    }
    button.set_valign(Align::Start);
    button
}

fn detail_text(step: &Step) -> String {
    let mut text = step.detail.clone();
    if let Some(seen) = &step.seen
        && !text.contains(seen)
    {
        text.push_str("\nSeen: ");
        text.push_str(seen);
    }
    text
}
/// The bar under the pill while the service waits for a confirmation,
/// shown whether or not the drawer is open.
pub struct ConfirmBar {
    pub root: gtk::Box,
    question: gtk::Label,
    pub no: gtk::Button,
    pub yes: gtk::Button,
    /// The question the bar is showing right now, so a click can be tied
    /// to it and never approve an older question.
    shown: Rc<RefCell<Option<String>>>,
}

pub fn build_confirm() -> ConfirmBar {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    root.add_css_class("confirm");
    root.set_size_request(560, 52);
    root.set_visible(false);

    let question = gtk::Label::new(None);
    question.set_hexpand(true);
    question.set_xalign(0.0);
    // The question can carry the model's sentence about a risky action and
    // the details the user never gave, so it runs long: wrap it instead of
    // cutting it off, and let the bar grow to the text.
    question.set_wrap(true);
    question.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    question.set_valign(Align::Center);

    let no = gtk::Button::with_label("Don't do it");
    no.set_valign(Align::Center);

    let yes = gtk::Button::with_label("Go ahead");
    yes.add_css_class("confirm-yes");
    yes.set_valign(Align::Center);

    root.append(&question);
    root.append(&no);
    root.append(&yes);
    ConfirmBar {
        root,
        question,
        no,
        yes,
        shown: Rc::new(RefCell::new(None)),
    }
}

impl ConfirmBar {
    pub fn is_visible(&self) -> bool {
        self.root.is_visible()
    }

    /// Shows the question. Returns true when the bar just appeared, so the
    /// caller can move focus to "Don't do it".
    pub fn show(&self, question: &str) -> bool {
        let appeared = !self.root.is_visible();
        *self.shown.borrow_mut() = Some(question.to_string());
        self.question.set_label(question);
        self.question.set_tooltip_text(Some(question));
        self.root.set_visible(true);
        appeared
    }

    /// Moves focus to "Don't do it" once the bar is mapped, which is what
    /// makes the grab land at all right after it appears.
    pub fn focus_no(&self) {
        let no = self.no.clone();
        glib::idle_add_local_once(move || {
            no.grab_focus();
        });
    }

    pub fn hide(&self) {
        *self.shown.borrow_mut() = None;
        self.root.set_visible(false);
    }

    /// The question the bar is showing, or `None` while it is hidden.
    pub fn shown_question(&self) -> Option<String> {
        self.shown.borrow().clone()
    }
}

/// The bar above the pill while the agent needs an answer only the user can
/// give. The reply is sent from the entry.
pub struct QuestionBar {
    pub root: gtk::Box,
    label: gtk::Label,
}

pub fn build_question() -> QuestionBar {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    root.add_css_class("question");
    root.set_size_request(560, 44);
    root.set_visible(false);

    let label = gtk::Label::new(None);
    label.set_hexpand(true);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::Word);
    label.set_yalign(0.5);
    root.append(&label);

    QuestionBar { root, label }
}

impl QuestionBar {
    pub fn show(&self, question: &str) {
        self.label.set_label(question);
        self.label.set_tooltip_text(Some(question));
        self.root.set_visible(true);
    }

    pub fn hide(&self) {
        self.root.set_visible(false);
    }
}
