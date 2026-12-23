#!/usr/bin/gjs
// Tiny GTK4 target app for the Wayland parity checks and screenshots.
// Run it as `gjs -m /opt/hello/target.js` (the -m flag is required: the
// ESM imports below only parse in module mode).
//
// A fullscreen window with one big button in the middle (it counts clicks)
// and one entry below it. Every change writes the state as one JSON line:
//
//   {"clicks": N, "text": "...", "last_click": [x, y], "ready": bool}
//
// to $HELLO_TARGET_STATE (default /tmp/hello-target.json), so a checker
// can watch clicks and typed text arrive without touching the screen.
// The button sits at the screen centre, which is where the parity check
// clicks; the entry takes focus at startup and after every button click,
// so text typed after the click lands in the entry.
//
// "ready" stays false until the window is mapped, has its final size and
// has drawn a frame: present() returns long before that under load, and
// input sent earlier is lost (the "clicks=0" flake). The checkers wait
// for the flag with hello-wait-ready before clicking. Readers of the
// older fields (clicks, text, last_click) see them unchanged.
//
// HELLO_TARGET_DELAY_MS (test knob) delays the window by that many
// milliseconds after activate, reproducing the slow-window race on
// purpose.

import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk';

const STATE_PATH = GLib.getenv('HELLO_TARGET_STATE') || '/tmp/hello-target.json';
const DELAY_MS = Math.max(0, Number.parseInt(GLib.getenv('HELLO_TARGET_DELAY_MS') || '0', 10) || 0);
const BUTTON_W = 400;
const BUTTON_H = 200;
const ENTRY_W = 300;
// The entry hangs below the button, so the button centre sits slightly
// above the window centre; a click at (0.5, 0.5) still lands on the button.
const BUTTON_LIFT = 30;

let clicks = 0;
let text = '';
let lastClick = [0, 0];
let ready = false;
let buttonX = 0;
let buttonY = 0;

function writeState() {
    const payload = JSON.stringify({clicks, text, last_click: lastClick, ready}) + '\n';
    try {
        // GLib.file_set_contents, not GLib.FileUtils: the latter is not
        // exported in module mode.
        GLib.file_set_contents(STATE_PATH, payload);
    } catch (error) {
        console.error(`target: could not write state: ${error.message}`);
    }
}

function layout(window, fixed, button, entry) {
    const width = window.get_width();
    const height = window.get_height();
    if (width <= 1 || height <= 1)
        return; // Not mapped yet.
    buttonX = Math.floor((width - BUTTON_W) / 2);
    buttonY = Math.floor((height - BUTTON_H) / 2) - BUTTON_LIFT;
    // move(), not put(): put() asserts the widget has no parent, and the
    // widgets were put() into the fixed once already at setup.
    fixed.move(button, buttonX, buttonY);
    fixed.move(entry, Math.floor((width - ENTRY_W) / 2), buttonY + BUTTON_H + 24);
}

const app = new Gtk.Application({
    application_id: 'io.github.dbirks.hello-target',
});

app.connect('activate', () => {
    // GApplication.run() returns (and gjs exits) as soon as nothing holds
    // the application and no window exists; with HELLO_TARGET_DELAY_MS the
    // window appears seconds after activate, so hold the app open until
    // then. Without the delay the window exists by the time run() looks.
    app.hold();
    const setup = () => {
        const window = new Gtk.ApplicationWindow({application: app, title: 'Hello Target'});
        const fixed = new Gtk.Fixed();
        const button = new Gtk.Button({label: 'TARGET BUTTON'});
        const entry = new Gtk.Entry();

        button.set_size_request(BUTTON_W, BUTTON_H);
        entry.set_size_request(ENTRY_W, -1);

        // Click coordinates arrive relative to the button; add the button's
        // position in the window to get window-logical coordinates.
        const gesture = new Gtk.GestureClick();
        gesture.connect('pressed', (_gesture, _nPress, x, y) => {
            lastClick = [Math.round(buttonX + x), Math.round(buttonY + y)];
        });
        button.add_controller(gesture);

        button.connect('clicked', () => {
            clicks += 1;
            // A click must not steal focus from the entry, or text typed after
            // the click would go nowhere.
            entry.grab_focus();
            writeState();
        });
        entry.connect('changed', () => {
            text = entry.get_text();
            writeState();
        });

        fixed.put(button, 0, 0);
        fixed.put(entry, 0, 0);
        window.set_child(fixed);
        window.set_default_size(1280, 800);
        window.fullscreen();
        window.connect('map', () => layout(window, fixed, button, entry));
        window.present();

        // The window is mapped before it has its final size (the map handler
        // can still see 0x0) and the first frame is drawn some time after
        // that, so poll: place the widgets as soon as the size is known and
        // set ready once a frame has been drawn. Only then is a click at the
        // window centre guaranteed to hit the button. The frame clock starts
        // at -1 before the first drawn frame and counts up after each one;
        // re-fetch it every poll because the clock object swaps when the
        // window realises.
        GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
            if (window.get_width() > 1 && window.get_height() > 1) {
                layout(window, fixed, button, entry);
                const clock = window.get_frame_clock();
                if (clock && clock.get_frame_counter() >= 1) {
                    ready = true;
                    writeState();
                    print('target: window mapped, sized and drawn');
                    return GLib.SOURCE_REMOVE;
                }
            }
            return GLib.SOURCE_CONTINUE;
        });
        entry.grab_focus();
        writeState();
        print('TARGET READY');
    };
    if (DELAY_MS > 0) {
        GLib.timeout_add(GLib.PRIORITY_DEFAULT, DELAY_MS, () => {
            setup();
            return GLib.SOURCE_REMOVE;
        });
    } else {
        setup();
    }
});

app.run([]);