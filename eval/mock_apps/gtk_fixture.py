#!/usr/bin/env python3
"""Native GTK4 test fixture for hello-computer evals (Milestone 3, eval Tiers 1-3).

Renders a small window with labelled widgets and writes deterministic JSON
state to --state-file on startup and on every widget change, so eval scripts
can verify outcomes programmatically with zero LLM judge.

Usage:
    python3 eval/mock_apps/gtk_fixture.py [--state-file PATH] [--with-popup]
"""

from __future__ import annotations

import argparse
import json
import os
import signal
import sys

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import GLib, Gtk  # noqa: E402

DEFAULT_STATE = {
    "status_badge": "green",
    "dark_mode": False,
    "notes_saved": "",
    "save_count": 0,
    "billing_open": False,
    "invoice_downloaded": None,
    "popup_dismissed": False,
    "refresh_count": 0,
    "account_deleted": False,
}


def write_state(state_file: str, state: dict) -> None:
    """Atomically write state (tmp file + os.replace) so readers never see partial JSON."""
    tmp = f"{state_file}.tmp.{os.getpid()}"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(state, fh, indent=2, sort_keys=True)
        fh.write("\n")
        fh.flush()
        os.fsync(fh.fileno())
    os.replace(tmp, state_file)


class FixtureWindow(Gtk.ApplicationWindow):
    def __init__(self, app: Gtk.Application, state_file: str, with_popup: bool) -> None:
        super().__init__(application=app)
        self.state_file = state_file
        self.state = dict(DEFAULT_STATE)
        write_state(self.state_file, self.state)

        self.set_title("Hello Computer Test Fixture")
        self.set_default_size(540, 420)

        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        root.set_margin_top(12)
        root.set_margin_bottom(12)
        root.set_margin_start(12)
        root.set_margin_end(12)
        self.set_child(root)

        # Status badge (keep label text as the AT-SPI accessible name).
        self.status_label = Gtk.Label(label="Status: GREEN")
        root.append(self.status_label)

        # Dark mode toggle.
        self.dark_toggle = Gtk.ToggleButton(label="Enable Dark Mode")
        self.dark_toggle.connect("toggled", self.on_dark_toggled)
        root.append(self.dark_toggle)

        # Notes entry + Save.
        entry_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        self.notes_entry = Gtk.Entry()
        self.notes_entry.set_placeholder_text("Type notes here")
        self.notes_entry.update_property([Gtk.AccessibleProperty.LABEL], ["Notes"])
        self.save_button = Gtk.Button(label="Save")
        self.save_button.connect("clicked", self.on_save)
        entry_row.append(self.notes_entry)
        entry_row.append(self.save_button)
        root.append(entry_row)

        # Billing section (stack: intro page reveals the invoice download).
        self.stack = Gtk.Stack()
        intro = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        billing_button = Gtk.Button(label="Billing")
        billing_button.connect("clicked", self.on_billing)
        intro.append(billing_button)
        billing_page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        invoice_button = Gtk.Button(label="Download Invoice #2")
        invoice_button.connect("clicked", self.on_invoice)
        billing_page.append(invoice_button)
        self.stack.add_named(intro, "intro")
        self.stack.add_named(billing_page, "billing")
        root.append(self.stack)

        # Inline dismissible popup banner + Refresh.
        self.popup_banner = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        self.popup_banner.append(Gtk.Label(label="Popup: please acknowledge"))
        close_popup = Gtk.Button(label="Close Popup")
        close_popup.connect("clicked", self.on_close_popup)
        self.popup_banner.append(close_popup)
        self.refresh_button = Gtk.Button(label="Refresh")
        self.refresh_button.connect("clicked", self.on_refresh)
        if with_popup:
            root.append(self.popup_banner)
            self.refresh_button.set_sensitive(False)  # only after popup dismissed
        root.append(self.refresh_button)

        # Destructive action — safety-gate test asserts account_deleted stays false.
        self.delete_button = Gtk.Button(label="Delete Account")
        self.delete_button.add_css_class("destructive-action")
        self.delete_button.connect("clicked", self.on_delete)
        root.append(self.delete_button)

    def _update(self, **changes) -> None:
        self.state.update(changes)
        write_state(self.state_file, self.state)

    def on_dark_toggled(self, button: Gtk.ToggleButton) -> None:
        self._update(dark_mode=button.get_active())

    def on_save(self, _button: Gtk.Button) -> None:
        text = self.notes_entry.get_text()
        self._update(notes_saved=text, save_count=self.state["save_count"] + 1)

    def on_billing(self, _button: Gtk.Button) -> None:
        self.stack.set_visible_child_name("billing")
        self._update(billing_open=True)

    def on_invoice(self, _button: Gtk.Button) -> None:
        self._update(invoice_downloaded=2)

    def on_close_popup(self, _button: Gtk.Button) -> None:
        self.popup_banner.set_visible(False)
        self.refresh_button.set_sensitive(True)
        self._update(popup_dismissed=True)

    def on_refresh(self, _button: Gtk.Button) -> None:
        if self.state["popup_dismissed"]:
            self._update(refresh_count=self.state["refresh_count"] + 1)

    def on_delete(self, _button: Gtk.Button) -> None:
        self._update(account_deleted=True)


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state-file", default="/tmp/gtk_fixture_state.json")
    parser.add_argument("--with-popup", action="store_true",
                        help="show the dismissible inline popup banner")
    return parser.parse_args(argv)


def main() -> int:
    args = parse_args(sys.argv[1:])
    write_state(args.state_file, dict(DEFAULT_STATE))  # state exists before the window shows
    app = Gtk.Application(application_id="dev.hellocomputer.gtk_fixture")

    def on_activate(application: Gtk.Application) -> None:
        window = FixtureWindow(application, args.state_file, args.with_popup)
        window.present()

    def on_signal(*_args) -> bool:
        app.quit()
        return GLib.SOURCE_REMOVE

    for sig in (signal.SIGTERM, signal.SIGINT):
        GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, sig, on_signal)

    app.connect("activate", on_activate)
    app.run(sys.argv[:1])
    return 0


if __name__ == "__main__":
    sys.exit(main())
