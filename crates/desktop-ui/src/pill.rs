//! The pill: status dot, text entry, microphone toggle, Stop button and the
//! chevron that opens the drawer. Built by `main.rs`, which wires the signals.

use gtk::{
    Align, Entry, EventSequenceState, GestureDrag, PickFlags, Text, ToggleButton, gdk, prelude::*,
};
use gtk4 as gtk;

/// All the widgets the pill is made of.
pub struct Pill {
    pub root: gtk::Box,
    pub dot: gtk::Box,
    pub entry: gtk::Entry,
    pub mic: ToggleButton,
    pub stop: gtk::Button,
    pub chevron: gtk::Button,
}

/// Builds the 560 x 52 pill and makes its background draggable.
pub fn build(window: &gtk::ApplicationWindow) -> Pill {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    root.add_css_class("pill");
    root.set_size_request(560, 52);

    let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    dot.add_css_class("dot");
    dot.add_css_class("dot-idle");
    dot.set_size_request(10, 10);
    dot.set_valign(Align::Center);
    dot.set_tooltip_text(Some("Idle"));

    let entry = Entry::new();
    entry.add_css_class("pill-entry");
    entry.set_has_frame(false);
    entry.set_placeholder_text(Some("What should I do?"));
    entry.set_hexpand(true);
    entry.set_valign(Align::Center);

    let mic = ToggleButton::new();
    mic.set_icon_name("audio-input-microphone-symbolic");
    mic.set_valign(Align::Center);
    mic.set_tooltip_text(Some("Microphone"));
    // Hidden until the service says a microphone is available.
    mic.set_visible(false);

    let stop = gtk::Button::from_icon_name("process-stop-symbolic");
    stop.set_valign(Align::Center);
    stop.set_tooltip_text(Some("Stop"));
    stop.set_visible(false);

    let chevron = gtk::Button::from_icon_name("pan-down-symbolic");
    chevron.set_valign(Align::Center);
    chevron.set_tooltip_text(Some("Show steps"));

    root.append(&dot);
    root.append(&entry);
    root.append(&mic);
    root.append(&stop);
    root.append(&chevron);

    add_drag(window);

    Pill {
        root,
        dot,
        entry,
        mic,
        stop,
        chevron,
    }
}

/// Makes the pill background drag the whole window.
///
/// The gesture watches every press in the capture phase, then refuses the
/// ones that landed on the entry, a button or any text, so typing and
/// clicking still work. Everything else starts a compositor move.
fn add_drag(window: &gtk::ApplicationWindow) {
    let drag = GestureDrag::new();
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = window.downgrade();
    drag.connect_drag_begin(move |gesture, x, y| {
        let mut picked = gesture
            .widget()
            .and_then(|widget| widget.pick(x, y, PickFlags::DEFAULT));
        while let Some(widget) = picked {
            if widget.is::<Entry>() || widget.is::<gtk::Button>() || widget.is::<Text>() {
                gesture.set_state(EventSequenceState::Denied);
                return;
            }
            picked = widget.parent();
        }
        let Some(window) = weak.upgrade() else {
            return;
        };
        let Some(event) = gesture.current_event() else {
            return;
        };
        let Some(device) = event.device() else {
            return;
        };
        if let Some(surface) = window.surface().and_downcast::<gdk::Toplevel>() {
            // x and y are already relative to the window, which is the
            // surface begin_move wants.
            surface.begin_move(&device, 1, x, y, event.time());
        }
    });
    window.add_controller(drag);
}
