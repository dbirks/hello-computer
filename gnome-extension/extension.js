// Companion extension for the hello-computer desktop agent (agent serve):
// draws a ring where the agent acts, pins its pill window under the panel,
// and exports the focused window over D-Bus. disable() undoes it all.

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Config from 'resource:///org/gnome/shell/misc/config.js';
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

import {actionPoint, FADE_MS, isActionExec, isPlannerRequest, labelFor,
    parseLine, pointToStage, VISIBLE_MS} from './lib.js';

const SOCKET_FILE = 'hello-computer.sock';
const RECONNECT_MS = 2000;
const RING_RADIUS = 24;
const RING_WIDTH = 3;
const RING_BOX = 2 * (RING_RADIUS + RING_WIDTH); // room for the dark outline
const ACCENT = [0x4c / 255, 0x8d / 255, 0xff / 255]; // #4c8dff, for cairo
const PANEL_GAP = 12;
const PIN_APP_IDS = new Set(['hello-computer-ui', 'io.github.dbirks.hellocomputer']);
const DBUS_NAME = 'io.github.dbirks.HelloComputer.Shell';
const DBUS_PATH = '/io/github/dbirks/HelloComputer/Shell';
// GNOME 50 removed the affectsInputRegion chrome parameter (chrome actors
// are no longer part of any input region; what keeps an actor out of the
// pick path is its reactive flag). GNOME 49 still knows the parameter and
// defaults it to true, so pass false there explicitly.
const HAS_CHROME_INPUT_REGION = Number.parseInt(Config.PACKAGE_VERSION, 10) < 50;
const DBUS_IFACE_XML = '<node><interface name="io.github.dbirks.HelloComputer.Shell">'
    + '<method name="GetActiveWindow">'
    + '<arg name="title" type="s" direction="out"/>'
    + '<arg name="class" type="s" direction="out"/>'
    + '</method></interface></node>';

export default class HelloComputerExtension extends Extension {
    enable() {
        this._enabled = true;
        this._reconnectSource = this._hideSource = 0;
        this._socketConnection = this._input = null;
        this._pinnedWindows = [];
        // Same source of truth gnome-shell itself uses for animations.
        this._stSettings = St.Settings.get();
        this._animationsEnabled = this._stSettings.enableAnimations;
        this._animationsChangedId = this._stSettings.connect('notify::enable-animations', () => {
            this._animationsEnabled = this._stSettings.enableAnimations;
        });
        this._buildOverlay();
        this._connect();
        this._windowCreatedId = global.display.connect('window-created',
            (display, window) => this._considerWindow(window));
        for (const actor of global.get_window_actors())
            this._considerWindow(actor.get_meta_window());
        this._setupDBus();
    }

    disable() {
        this._enabled = false;
        for (const key of ['_hideSource', '_reconnectSource'])
            if (this[key])
                GLib.Source.remove(this[key]);
        this._closeSocket();
        if (this._overlay) {
            this._overlay.visible = false;
            Main.layoutManager.removeChrome(this._overlay);
            this._overlay.destroy();
            this._overlay = this._ring = this._label = null;
        }
        // Undo the pinning; the windows may be gone by now, so each call is
        // best-effort.
        for (const {window, sizeChangedId, unmanagedId} of this._pinnedWindows) {
            if (sizeChangedId) {
                try { window.disconnect(sizeChangedId); } catch (e) { /* window gone */ }
            }
            if (unmanagedId) {
                try { window.disconnect(unmanagedId); } catch (e) { /* window gone */ }
            }
            try { window.unmake_above(); } catch (e) { /* window gone */ }
            try { window.unstick(); } catch (e) { /* window gone */ }
        }
        this._pinnedWindows = [];
        if (this._animationsChangedId)
            this._stSettings.disconnect(this._animationsChangedId);
        if (this._windowCreatedId)
            global.display.disconnect(this._windowCreatedId);
        this._teardownDBus();
    }

    _buildOverlay() {
        // reactive: false keeps the overlay out of the pick path; Clutter
        // actors default to reactive=false, but the flag is set on every
        // actor of the subtree (including the label's internal ClutterText)
        // so no part of the overlay can ever claim a click. addTopChrome
        // puts it above windows without claiming struts.
        this._overlay = new Clutter.Actor({reactive: false, visible: false});
        this._ring = new St.DrawingArea({width: RING_BOX, height: RING_BOX, reactive: false});
        this._ring.connect('repaint', area => this._paintRing(area));
        this._label = new St.Label({
            text: '',
            reactive: false,
            style: 'color: #ffffff; background-color: rgba(12, 12, 12, 0.8);'
                + ' border-radius: 6px; padding: 2px 8px; font-size: 10pt;',
        });
        // St.Label renders through an internal ClutterText; make sure that
        // one stays out of the pick path too.
        if (this._label.clutterText)
            this._label.clutterText.reactive = false;
        this._overlay.add_child(this._ring);
        this._overlay.add_child(this._label);
        const params = {affectsStruts: false};
        if (HAS_CHROME_INPUT_REGION)
            params.affectsInputRegion = false;
        Main.layoutManager.addTopChrome(this._overlay, params);
    }
    _paintRing(area) {
        const cr = area.get_context();
        const center = RING_BOX / 2;
        // Dark outline first, then the accent ring, so it reads on any bg.
        cr.setLineWidth(RING_WIDTH + 2);
        cr.setSourceRGBA(0, 0, 0, 0.9);
        cr.arc(center, center, RING_RADIUS, 0, 2 * Math.PI);
        cr.stroke();
        cr.setLineWidth(RING_WIDTH);
        cr.setSourceRGBA(ACCENT[0], ACCENT[1], ACCENT[2], 1);
        cr.arc(center, center, RING_RADIUS, 0, 2 * Math.PI);
        cr.stroke();
        cr.$dispose();
    }

    _connect() {
        if (!this._enabled)
            return;
        const runtimeDir = GLib.getenv('XDG_RUNTIME_DIR');
        if (!runtimeDir) {
            this._scheduleReconnect();
            return;
        }
        const address = new Gio.UnixSocketAddress({path: `${runtimeDir}/${SOCKET_FILE}`});
        const client = new Gio.SocketClient();
        client.connect_async(address, null, (c, result) => {
            if (!this._enabled)
                return;
            let connection = null;
            try {
                connection = c.connect_finish(result);
            } catch (e) {
                // No agent (or no socket) yet; retry later, quietly.
            }
            if (!connection) {
                this._scheduleReconnect();
                return;
            }
            this._socketConnection = connection;
            this._input = new Gio.DataInputStream({base_stream: connection.get_input_stream()});
            this._readLine();
        });
    }
    _readLine() {
        this._input.read_line_async(GLib.PRIORITY_DEFAULT, null, (source, result) => {
            if (!this._enabled)
                return;
            let bytes = null;
            try {
                [bytes] = source.read_line_finish(result);
            } catch (e) {
                // Connection error; bytes stays null and is handled below.
            }
            if (bytes === null) { // EOF or error: the agent hung up.
                this._closeSocket();
                this._scheduleReconnect();
                return;
            }
            const msg = parseLine(decodeLine(bytes));
            if (msg)
                this._onMessage(msg);
            this._readLine();
        });
    }
    _closeSocket() {
        this._input = null;
        if (this._socketConnection) {
            // Closing the connection closes its socket; pending reads are
            // guarded by _enabled.
            try { this._socketConnection.close(null); } catch (e) { /* best-effort */ }
            this._socketConnection = null;
        }
    }
    _scheduleReconnect() {
        if (!this._enabled || this._reconnectSource)
            return;
        this._reconnectSource = GLib.timeout_add(GLib.PRIORITY_DEFAULT, RECONNECT_MS, () => {
            this._reconnectSource = 0;
            this._connect();
            return GLib.SOURCE_REMOVE;
        });
    }

    _onMessage(msg) {
        if (isPlannerRequest(msg)) {
            // The agent is about to screenshot: hide so the model never sees it.
            this._hideOverlay();
            return;
        }
        if (!isActionExec(msg))
            return;
        const point = actionPoint(msg);
        if (!point)
            return; // wait, type and press have no position to draw.
        this._showAction(point, msg.event.target);
    }
    _showAction(fraction, target) {
        const monitor = Main.layoutManager.primaryMonitor;
        if (!monitor)
            return;
        this._overlay.remove_all_transitions(); // cancel any fade in flight
        // Positions are 0-1 fractions of the primary monitor.
        const local = pointToStage(fraction, monitor.width, monitor.height);
        this._overlay.set_position(monitor.x, monitor.y);
        this._overlay.set_size(monitor.width, monitor.height);
        this._ring.set_position(local.x - RING_BOX / 2, local.y - RING_BOX / 2);

        const text = labelFor(target);
        this._label.text = text;
        // Centre the label under the ring; its width is 0 before first alloc.
        const width = this._label.width > 0 ? this._label.width : text.length * 7 + 16;
        const lx = Math.max(4, Math.min(local.x - width / 2, monitor.width - width - 4));
        const ly = Math.min(local.y + RING_BOX / 2 + 4, monitor.height - 24);
        this._label.set_position(lx, ly);

        this._overlay.opacity = 255;
        this._overlay.visible = true;
        if (this._hideSource)
            GLib.Source.remove(this._hideSource);
        this._hideSource = GLib.timeout_add(GLib.PRIORITY_DEFAULT, VISIBLE_MS, () => {
            this._hideSource = 0;
            this._fadeOut();
            return GLib.SOURCE_REMOVE;
        });
    }
    _fadeOut() {
        if (!this._overlay.visible)
            return;
        if (!this._animationsEnabled) {
            this._hideOverlay();
            return;
        }
        // ease() runs on the actor itself, so it always ticks; onComplete
        // only fires if the fade is not cancelled by remove_all_transitions.
        this._overlay.ease({
            opacity: 0,
            duration: FADE_MS,
            mode: Clutter.AnimationMode.EASE_OUT_QUAD,
            onComplete: () => this._hideOverlay(),
        });
    }
    _hideOverlay() {
        if (this._hideSource) {
            GLib.Source.remove(this._hideSource);
            this._hideSource = 0;
        }
        this._overlay.remove_all_transitions();
        this._overlay.visible = false;
    }

    _considerWindow(window) {
        if (!this._enabled || !window)
            return;
        // _pinnedWindows is reset by enable(); a property on the window would
        // survive the lock-screen disable/enable cycle and block re-pinning.
        if (this._pinnedWindows.some(entry => entry.window === window))
            return;
        const ids = [window.get_wm_class(), window.get_gtk_application_id()];
        if (!ids.some(id => id && PIN_APP_IDS.has(id.toLowerCase())))
            return;
        window.make_above();
        window.stick();
        this._moveToTopCentre(window);
        // The window may not be mapped yet, so repeat the move once it gets
        // its first size; track the handlers so disable() can undo them.
        const entry = {window, sizeChangedId: 0, unmanagedId: 0};
        this._pinnedWindows.push(entry);
        entry.sizeChangedId = window.connect('size-changed', () => {
            window.disconnect(entry.sizeChangedId);
            entry.sizeChangedId = 0;
            if (this._enabled)
                this._moveToTopCentre(window);
        });
        // Drop the entry when the window goes away so disable() never touches
        // a dead window.
        entry.unmanagedId = window.connect('unmanaged', () => {
            const i = this._pinnedWindows.indexOf(entry);
            if (i >= 0)
                this._pinnedWindows.splice(i, 1);
        });
    }
    _moveToTopCentre(window) {
        const monitor = Main.layoutManager.primaryMonitor;
        if (!monitor)
            return;
        const rect = window.get_frame_rect();
        const width = rect && rect.width > 0 ? rect.width : 0;
        const panelHeight = Main.layoutManager.panelBox ? Main.layoutManager.panelBox.height : 0;
        const x = Math.round(monitor.x + (monitor.width - width) / 2);
        const y = Math.round(monitor.y + panelHeight + PANEL_GAP);
        // false = not a user operation, so mutter does not treat it as a drag.
        window.move_frame(false, x, y);
    }

    _setupDBus() {
        try {
            this._dbus = Gio.DBusExportedObject.wrapJSObject(DBUS_IFACE_XML, this);
            this._dbus.export(Gio.DBus.session, DBUS_PATH);
            this._dbusNameId = Gio.DBus.session.own_name(DBUS_NAME,
                Gio.BusNameOwnerFlags.NONE, null, null);
        } catch (e) {
            // If the name is taken the export is best-effort; the rest works.
            this._dbus = null;
            this._dbusNameId = 0;
        }
    }
    _teardownDBus() {
        if (this._dbus) {
            try { this._dbus.unexport(); } catch (e) { /* best-effort */ }
            this._dbus = null;
        }
        if (this._dbusNameId) {
            try { Gio.DBus.session.unown_name(this._dbusNameId); } catch (e) { /* best-effort */ }
            this._dbusNameId = 0;
        }
    }
    // D-Bus method GetActiveWindow() -> (ss). GJS appends the unix FD list
    // to the arguments; we ignore it.
    GetActiveWindow() {
        const window = global.display.get_focus_window();
        if (!window)
            return ['', ''];
        return [window.get_title() ?? '', window.get_wm_class() ?? window.get_gtk_application_id() ?? ''];
    }
}

// read_line_finish returns a NUL-terminated byte array; drop the trailing NULs.
function decodeLine(bytes) {
    let end = bytes.length;
    while (end > 0 && bytes[end - 1] === 0)
        end--;
    return new TextDecoder().decode(bytes.subarray(0, end));
}
