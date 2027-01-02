"""Automated UI visual-state screenshot harness for the three built windows.

Serves ``ui/dist/`` locally, drives headless Chrome/Chromium over the
Chrome DevTools Protocol (CDP) using a pure-stdlib WebSocket client (no
Playwright/Selenium), dispatches synthetic ``hello-event`` payloads through
the browser-preview hook ``window.__HELLO_DISPATCH_EVENT__`` (see
``ui/src/ipc.ts``), and captures one PNG per visual state:

    pill_idle.png        pill_fast.png        pill_slow.png
    pill_confirm.png     pill_takeover.png    pill_sentinel.png
    overlay_reticles.png debug_telemetry.png

Also verifies programmatically that no uncaught page errors occurred and
that ``overlay_clear`` leaves zero child SVG elements.

Usage:
    python3 harness/ui_visual_check.py [--artifacts DIR] [--dist DIR]
    python3 harness/ui_visual_check.py --self-test   # no Chrome needed

Chrome binary: ``$CHROME_BIN`` or google-chrome / google-chrome-stable /
chromium / chromium-browser on PATH.
"""

from __future__ import annotations

import argparse
import base64
import functools
import http.server
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import urllib.request
from pathlib import Path

PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
EXPECTED_SCREENSHOTS = (
    "pill_idle.png",
    "pill_fast.png",
    "pill_slow.png",
    "pill_confirm.png",
    "pill_takeover.png",
    "pill_sentinel.png",
    "overlay_reticles.png",
    "debug_telemetry.png",
)
CHROME_CANDIDATES = ("google-chrome", "google-chrome-stable", "chromium", "chromium-browser")
SLOW_SHORT_PLAN = "Stall detected on decoy; clicking Real Unlock button."


class VisualCheckError(RuntimeError):
    """Raised when a visual-state capture or verification fails."""


# ------------------------------------------------------------------ WebSocket

def encode_ws_frame(payload: bytes, opcode: int = 0x1, fin: bool = True,
                    mask_key: bytes | None = None) -> bytes:
    """Encode one WebSocket frame (RFC 6455). ``mask_key`` must be 4 bytes."""
    if mask_key is not None and len(mask_key) != 4:
        raise ValueError("mask_key must be exactly 4 bytes")
    first = (0x80 if fin else 0x00) | (opcode & 0x0F)
    masked = 0x80 if mask_key is not None else 0x00
    length = len(payload)
    if length < 126:
        header = bytes([first, masked | length])
    elif length < 65536:
        header = bytes([first, masked | 126]) + struct.pack(">H", length)
    else:
        header = bytes([first, masked | 127]) + struct.pack(">Q", length)
    if mask_key is None:
        return header + payload
    masked_payload = bytes(b ^ mask_key[i % 4] for i, b in enumerate(payload))
    return header + mask_key + masked_payload


def decode_ws_frame(data: bytes) -> tuple[bool, int, bytes, int]:
    """Decode one complete frame from the front of ``data``.

    Returns ``(fin, opcode, payload, bytes_consumed)`` with any masking
    already undone. Raises ``ValueError`` if ``data`` is truncated.
    """
    if len(data) < 2:
        raise ValueError("truncated WebSocket frame: header missing")
    first, second = data[0], data[1]
    fin = bool(first & 0x80)
    opcode = first & 0x0F
    masked = bool(second & 0x80)
    length = second & 0x7F
    offset = 2
    if length == 126:
        if len(data) < offset + 2:
            raise ValueError("truncated WebSocket frame: 16-bit length missing")
        length = struct.unpack(">H", data[offset:offset + 2])[0]
        offset += 2
    elif length == 127:
        if len(data) < offset + 8:
            raise ValueError("truncated WebSocket frame: 64-bit length missing")
        length = struct.unpack(">Q", data[offset:offset + 8])[0]
        offset += 8
    mask_key: bytes | None = None
    if masked:
        if len(data) < offset + 4:
            raise ValueError("truncated WebSocket frame: mask key missing")
        mask_key = data[offset:offset + 4]
        offset += 4
    if len(data) < offset + length:
        raise ValueError("truncated WebSocket frame: payload missing")
    payload = data[offset:offset + length]
    if mask_key is not None:
        payload = bytes(b ^ mask_key[i % 4] for i, b in enumerate(payload))
    return fin, opcode, payload, offset + length


def validate_png(data: bytes) -> tuple[int, int]:
    """Validate a PNG signature/IHDR header; return ``(width, height)``."""
    if len(data) < 33:
        raise ValueError(f"PNG too short: {len(data)} bytes")
    if data[:8] != PNG_SIGNATURE:
        raise ValueError("invalid PNG signature")
    if data[12:16] != b"IHDR":
        raise ValueError("PNG missing IHDR chunk")
    width, height = struct.unpack(">II", data[16:24])
    if width <= 0 or height <= 0:
        raise ValueError(f"invalid PNG dimensions {width}x{height}")
    return width, height


# ------------------------------------------------------------- Event payloads

def make_routing(**overrides) -> dict:
    """A ``RoutingState`` payload with sensible visual-test defaults."""
    routing = {
        "escalations_used": 0,
        "sticky_remaining": 0,
        "stall_detected": False,
        "stall_count": 0,
        "repeat_action_count": 0,
        "same_frame_count": 0,
        "verify_before_finish": True,
        "max_slow_steps_per_ep": 3,
    }
    routing.update(overrides)
    return routing


def episode_state_changed(state, mode="skycua_dual", episode_id="ep-visual-1",
                          detail=None) -> dict:
    return {"type": "episode_state_changed", "episode_id": episode_id,
            "state": state, "mode": mode, "detail": detail}


def step_telemetry(step, route, rtt_ms, episode_id="ep-visual-1", diff_ratio=0.01,
                   routing=None, short_plan=None, actions=None) -> dict:
    return {
        "type": "step_telemetry",
        "episode_id": episode_id,
        "step": step,
        "route": route,
        "rtt_ms": rtt_ms,
        "diff_ratio": diff_ratio,
        "routing": routing if routing is not None else make_routing(),
        "short_plan": short_plan,
        "actions": actions if actions is not None else [],
    }


def overlay_action(action, route, from_x=None, from_y=None, watch_only=False) -> dict:
    return {"type": "overlay_action", "from_x": from_x, "from_y": from_y,
            "action": action, "route": route, "watch_only": watch_only}


def safety_confirm_requested(reason, action_summary, timeout_secs=60) -> dict:
    return {"type": "safety_confirm_requested", "reason": reason,
            "action_summary": action_summary, "timeout_secs": timeout_secs}


def takeover_detected(reason="Human mouse movement detected", delta_px=42) -> dict:
    return {"type": "takeover_detected", "reason": reason, "delta_px": delta_px}


def voice_event(kind, text=None) -> dict:
    return {"type": "voice_event", "kind": kind, "text": text}


def dispatch_expression(event: dict) -> str:
    """JS expression dispatching ``event`` through the preview hook."""
    return f"window.__HELLO_DISPATCH_EVENT__({json.dumps(event, ensure_ascii=False)})"

# ----------------------------------------------------------------- CDP client

class WebSocketClient:
    """Minimal RFC 6455 client: handshake, masked sends, reassembly."""

    def __init__(self, sock: socket.socket):
        self.sock = sock

    @classmethod
    def connect(cls, ws_url: str, timeout: float = 15.0) -> "WebSocketClient":
        parsed = urllib.parse.urlparse(ws_url)
        if parsed.scheme != "ws":
            raise VisualCheckError(f"unsupported WebSocket scheme: {parsed.scheme!r}")
        host = parsed.hostname or "127.0.0.1"
        port = parsed.port or 80
        path = parsed.path or "/"
        if parsed.query:
            path += "?" + parsed.query
        sock = socket.create_connection((host, port), timeout=timeout)
        try:
            key = base64.b64encode(os.urandom(16)).decode("ascii")
            request = (
                f"GET {path} HTTP/1.1\r\n"
                f"Host: {host}:{port}\r\n"
                "Upgrade: websocket\r\n"
                "Connection: Upgrade\r\n"
                f"Sec-WebSocket-Key: {key}\r\n"
                "Sec-WebSocket-Version: 13\r\n"
                f"Origin: http://{host}:{port}\r\n\r\n"
            )
            sock.sendall(request.encode("ascii"))
            response = b""
            while b"\r\n\r\n" not in response:
                chunk = sock.recv(4096)
                if not chunk:
                    raise VisualCheckError("WebSocket handshake closed early")
                response += chunk
            status = response.split(b"\r\n", 1)[0].decode("ascii", "replace")
            if " 101 " not in status:
                raise VisualCheckError(f"WebSocket handshake failed: {status}")
        except Exception:
            sock.close()
            raise
        return cls(sock)

    def _recv_exact(self, n: int) -> bytes:
        chunks = bytearray()
        while len(chunks) < n:
            chunk = self.sock.recv(n - len(chunks))
            if not chunk:
                raise VisualCheckError("WebSocket connection closed")
            chunks += chunk
        return bytes(chunks)

    def send_text(self, text: str) -> None:
        self.sock.sendall(encode_ws_frame(text.encode("utf-8"), opcode=0x1,
                                          mask_key=os.urandom(4)))

    def _send_frame(self, opcode: int, payload: bytes) -> None:
        self.sock.sendall(encode_ws_frame(payload, opcode=opcode,
                                          mask_key=os.urandom(4)))

    def _recv_frame(self) -> tuple[bool, int, bytes]:
        header = self._recv_exact(2)
        second = header[1]
        length = second & 0x7F
        extra = b""
        if length == 126:
            extra = self._recv_exact(2)
            length = struct.unpack(">H", extra)[0]
        elif length == 127:
            extra = self._recv_exact(8)
            length = struct.unpack(">Q", extra)[0]
        mask_key: bytes | None = None
        if second & 0x80:
            mask_key = self._recv_exact(4)
        payload = self._recv_exact(length) if length else b""
        if mask_key is not None:
            payload = bytes(b ^ mask_key[i % 4] for i, b in enumerate(payload))
        return bool(header[0] & 0x80), header[0] & 0x0F, payload

    def recv_message(self) -> str:
        """Return one complete text message, reassembling fragments."""
        parts: list[bytes] = []
        while True:
            fin, opcode, payload = self._recv_frame()
            if opcode == 0x9:  # ping -> pong
                self._send_frame(0xA, payload)
                continue
            if opcode == 0xA:  # pong
                continue
            if opcode == 0x8:  # close
                raise VisualCheckError("WebSocket closed by peer")
            if opcode in (0x1, 0x2, 0x0):
                parts.append(payload)
                if fin:
                    return b"".join(parts).decode("utf-8")
            # Unknown opcodes are ignored.

    def close(self) -> None:
        try:
            self._send_frame(0x8, b"")
        except OSError:
            pass
        self.sock.close()


class CdpClient:
    """Browser-level CDP client using ``flatten`` target sessions."""

    def __init__(self, ws_url: str, timeout: float = 30.0):
        self.ws = WebSocketClient.connect(ws_url, timeout=timeout)
        self.timeout = timeout
        self._next_id = 1
        self.events: list[dict] = []

    def call(self, method: str, params: dict | None = None,
             session_id: str | None = None) -> dict:
        msg_id = self._next_id
        self._next_id += 1
        payload: dict = {"id": msg_id, "method": method, "params": params or {}}
        if session_id is not None:
            payload["sessionId"] = session_id
        self.ws.sock.settimeout(self.timeout)
        self.ws.send_text(json.dumps(payload))
        while True:
            message = json.loads(self.ws.recv_message())
            if message.get("id") != msg_id:
                if "method" in message:
                    self.events.append(message)
                continue
            if "error" in message:
                raise VisualCheckError(f"CDP {method} failed: {message['error']}")
            return message.get("result", {})

    def create_session(self, url: str = "about:blank") -> str:
        target = self.call("Target.createTarget", {"url": url})
        attached = self.call("Target.attachToTarget",
                             {"targetId": target["targetId"], "flatten": True})
        return attached["sessionId"]

    def evaluate(self, session_id: str, expression: str) -> object:
        result = self.call("Runtime.evaluate", {
            "expression": expression, "returnByValue": True,
            "awaitPromise": True,
        }, session_id=session_id)
        if "exceptionDetails" in result:
            detail = result["exceptionDetails"]
            raise VisualCheckError(
                f"Runtime.evaluate raised: {detail.get('text', '?')} "
                f"{detail.get('exception', {}).get('description', '')}".strip())
        return result.get("result", {}).get("value")

    def close(self) -> None:
        self.ws.close()


ERROR_COLLECTOR_JS = (
    "if (!window.__HELLO_PAGE_ERRORS__) { window.__HELLO_PAGE_ERRORS__ = []; "
    "window.addEventListener('error', function (e) { "
    "window.__HELLO_PAGE_ERRORS__.push(String(e.message || e.type)); }); "
    "window.addEventListener('unhandledrejection', function (e) { "
    "window.__HELLO_PAGE_ERRORS__.push('unhandledrejection: ' + String(e.reason)); }); }"
)


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def find_chrome(explicit: str | None = None) -> str:
    if explicit:
        if not os.path.isfile(explicit) or not os.access(explicit, os.X_OK):
            raise VisualCheckError(f"--chrome-bin not executable: {explicit}")
        return explicit
    env = os.environ.get("CHROME_BIN")
    if env:
        if os.path.isfile(env) and os.access(env, os.X_OK):
            return env
        raise VisualCheckError(f"CHROME_BIN not executable: {env}")
    for candidate in CHROME_CANDIDATES:
        found = shutil.which(candidate)
        if found:
            return found
    raise VisualCheckError(
        "no Chrome/Chromium found (set CHROME_BIN or install google-chrome/chromium)")


def wait_for_devtools(port: int, timeout: float = 20.0) -> dict:
    deadline = time.monotonic() + timeout
    last_error: Exception | None = None
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(
                    f"http://127.0.0.1:{port}/json/version", timeout=2) as resp:
                return json.loads(resp.read().decode("utf-8"))
        except Exception as exc:  # Chrome still starting
            last_error = exc
            time.sleep(0.2)
    raise VisualCheckError(f"DevTools endpoint not ready on port {port}: {last_error}")

# ------------------------------------------------------------------ harness

class VisualHarness:
    def __init__(self, dist_dir: Path, artifacts_dir: Path, chrome_bin: str,
                 timeout: float = 30.0):
        self.dist_dir = dist_dir
        self.artifacts_dir = artifacts_dir
        self.chrome_bin = chrome_bin
        self.timeout = timeout
        self.failures: list[str] = []
        self._http_server: http.server.ThreadingHTTPServer | None = None
        self._chrome: subprocess.Popen | None = None
        self._client: CdpClient | None = None
        self._user_data_dir: str | None = None

    # -- lifecycle -----------------------------------------------------
    def __enter__(self) -> "VisualHarness":
        for name in ("pill.html", "overlay.html", "debug.html"):
            if not (self.dist_dir / name).is_file():
                raise VisualCheckError(f"missing built UI: {self.dist_dir / name}")
        self.artifacts_dir.mkdir(parents=True, exist_ok=True)
        class _QuietHandler(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *args):  # keep harness output clean
                pass

        handler = functools.partial(_QuietHandler, directory=str(self.dist_dir))
        self._http_server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self._http_server.daemon_threads = True
        threading.Thread(target=self._http_server.serve_forever, daemon=True).start()
        self.base_url = f"http://127.0.0.1:{self._http_server.server_address[1]}"
        self._user_data_dir = tempfile.mkdtemp(prefix="hello-ui-visual-")
        debug_port = free_port()
        self._chrome = subprocess.Popen([
            self.chrome_bin, "--headless=new", "--no-sandbox", "--disable-gpu",
            f"--remote-debugging-port={debug_port}",
            "--remote-debugging-address=127.0.0.1",
            "--window-size=1280,720", f"--user-data-dir={self._user_data_dir}",
            "about:blank",
        ], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        version = wait_for_devtools(debug_port)
        self._client = CdpClient(version["webSocketDebuggerUrl"], timeout=self.timeout)
        return self

    def __exit__(self, *exc) -> None:
        if self._client is not None:
            self._client.close()
        if self._chrome is not None:
            self._chrome.terminate()
            try:
                self._chrome.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self._chrome.kill()
        if self._http_server is not None:
            self._http_server.shutdown()
            self._http_server.server_close()
        if self._user_data_dir:
            shutil.rmtree(self._user_data_dir, ignore_errors=True)

    # -- page helpers --------------------------------------------------
    def open_page(self, page: str, width: int, height: int) -> str:
        assert self._client is not None
        session = self._client.create_session("about:blank")
        self._client.call("Page.enable", session_id=session)
        self._client.call("Runtime.enable", session_id=session)
        self._client.call("Page.addScriptToEvaluateOnNewDocument",
                          {"source": ERROR_COLLECTOR_JS}, session_id=session)
        self._client.call("Emulation.setDeviceMetricsOverride", {
            "width": width, "height": height, "deviceScaleFactor": 1,
            "mobile": False,
        }, session_id=session)
        self._client.call("Page.navigate", {"url": f"{self.base_url}/{page}"},
                          session_id=session)
        self._wait_ready(session)
        return session

    def _wait_ready(self, session: str, timeout: float = 8.0) -> None:
        assert self._client is not None
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                ready = self._client.evaluate(
                    session,
                    "document.readyState === 'complete' && "
                    "typeof window.__HELLO_DISPATCH_EVENT__ === 'function'")
            except VisualCheckError:
                ready = False
            if ready:
                return
            time.sleep(0.1)
        raise VisualCheckError("page did not become ready with dispatch hook")

    def dispatch(self, session: str, events: list[dict], settle: float = 0.15) -> None:
        assert self._client is not None
        for event in events:
            self._client.evaluate(session, dispatch_expression(event))
            time.sleep(0.05)
        time.sleep(settle)

    def screenshot(self, session: str, name: str) -> Path:
        assert self._client is not None
        result = self._client.call("Page.captureScreenshot",
                                   {"format": "png", "captureBeyondViewport": False},
                                   session_id=session)
        data = base64.b64decode(result["data"])
        width, height = validate_png(data)
        path = self.artifacts_dir / name
        path.write_bytes(data)
        print(f"  {name}: {width}x{height} ({len(data)} bytes)")
        return path

    def check_no_page_errors(self, session: str, label: str) -> None:
        assert self._client is not None
        errors = self._client.evaluate(
            session, "(window.__HELLO_PAGE_ERRORS__ || []).slice()")
        if errors:
            self.failures.append(f"{label}: uncaught page errors: {errors}")
            print(f"  FAIL {label}: uncaught page errors: {errors}")
        else:
            print(f"  ok {label}: zero uncaught page errors")

    # -- captures ------------------------------------------------------
    def capture_pill(self, name: str, page: str, events: list[dict],
                     verify=None) -> None:
        print(f"[{name}]")
        session = self.open_page(page, 480, 140)
        if events:
            self.dispatch(session, events)
        if verify is not None:
            verify(session)
        self.screenshot(session, name)
        self.check_no_page_errors(session, name)

    def _verify_sentinel(self, session: str) -> None:
        assert self._client is not None
        state = self._client.evaluate(session, """(function () {
            var cs = getComputedStyle(document.body);
            return { hasClass: document.body.classList.contains('sentinel-mode'),
                     borderColor: cs.borderColor, borderWidth: cs.borderWidth,
                     borderStyle: cs.borderStyle };
        })()""")
        print(f"  sentinel: {state}")
        if not state.get("hasClass") or state.get("borderColor") != "rgb(255, 0, 255)" \
                or state.get("borderWidth") != "4px":
            self.failures.append(f"pill_sentinel: sentinel border not visible: {state}")

    def capture_overlay(self) -> None:
        print("[overlay_reticles.png]")
        session = self.open_page("overlay.html", 1280, 720)
        self.dispatch(session, [
            overlay_action({"kind": "click", "point": [0.35, 0.45]}, "fast",
                           from_x=0.15, from_y=0.75),
            overlay_action({"kind": "drag", "point": [0.55, 0.35],
                            "end_point": [0.85, 0.65]}, "native"),
            overlay_action({"kind": "hotkey", "keys": ["Control", "K"],
                            "point": [0.5, 0.55]}, "fast"),
        ], settle=0.12)
        self.screenshot(session, "overlay_reticles.png")
        self.check_no_page_errors(session, "overlay_reticles.png")
        # overlay_clear must leave zero child SVG reticle elements.
        assert self._client is not None
        self._client.evaluate(session, "window.__HELLO_DISPATCH_EVENT__({type: 'overlay_clear'})")
        remaining = self._client.evaluate(
            session, "document.getElementById('overlay-svg').childElementCount")
        toasts = self._client.evaluate(session, "document.getElementById('toasts').childElementCount")
        if remaining != 0 or toasts != 0:
            self.failures.append(
                f"overlay_clear: {remaining} SVG children, {toasts} toasts remain")
            print(f"  FAIL overlay_clear: svg={remaining} toasts={toasts}")
        else:
            print("  ok overlay_clear: 0 child SVG reticle elements")

    def capture_debug(self) -> None:
        print("[debug_telemetry.png]")
        session = self.open_page("debug.html", 960, 680)
        steps = [
            step_telemetry(1, "fast", 482, diff_ratio=0.0014),
            step_telemetry(2, "fast", 510, diff_ratio=0.0021),
            step_telemetry(3, "native", 1450, diff_ratio=0.0310,
                           routing=make_routing(escalations_used=1, stall_count=1)),
            step_telemetry(4, "fast", 465, diff_ratio=0.0009),
            step_telemetry(5, "native", 1680, diff_ratio=0.0440, short_plan=SLOW_SHORT_PLAN,
                           routing=make_routing(escalations_used=2, stall_count=2,
                                                repeat_action_count=1)),
            step_telemetry(6, "fast", 495, diff_ratio=0.0011,
                           routing=make_routing(escalations_used=2, stall_detected=True,
                                                stall_count=3, repeat_action_count=1,
                                                same_frame_count=2)),
        ]
        self.dispatch(session, steps + [
            voice_event("listening"),
            voice_event("transcript", "Open the settings page"),
            voice_event("speaking", "On it."),
            voice_event("tool_call", "act: click Unlock"),
        ], settle=0.2)
        assert self._client is not None
        state = self._client.evaluate(session, """(function () {
            return { sparkline: document.getElementById('sparkline').childElementCount,
                     filmstrip: document.getElementById('filmstrip').childElementCount,
                     voice: document.getElementById('voice-feed').childElementCount,
                     rttSummary: document.getElementById('rtt-summary').textContent,
                     routeBadge: document.getElementById('route-badge').textContent,
                     episodeBadge: document.getElementById('episode-badge').textContent,
                     stall: document.getElementById('c-stall').textContent,
                     stallCount: document.getElementById('c-stall-count').textContent };
        })()""")
        print(f"  debug state: {state}")
        problems = []
        if state.get("sparkline", 0) < 1:
            problems.append("sparkline has no polyline")
        if state.get("filmstrip") != 9:
            problems.append(f"filmstrip has {state.get('filmstrip')} cards, expected 9")
        if state.get("voice", 0) < 4:
            problems.append(f"voice-feed has {state.get('voice')} entries, expected >= 4")
        if "6 steps" not in str(state.get("rttSummary", "")):
            problems.append(f"rtt-summary missing '6 steps': {state.get('rttSummary')}")
        if problems:
            self.failures.append("debug_telemetry: " + "; ".join(problems))
            print(f"  FAIL debug_telemetry: {problems}")
        else:
            print("  ok debug_telemetry: sparkline + 9-frame strip + counters rendered")
        self.screenshot(session, "debug_telemetry.png")
        self.check_no_page_errors(session, "debug_telemetry.png")

    def run_all(self) -> None:
        self.capture_pill("pill_idle.png", "pill.html", [])
        self.capture_pill("pill_fast.png", "pill.html", [
            episode_state_changed("fast_acting"),
            step_telemetry(1, "fast", 482),
        ])
        self.capture_pill("pill_slow.png", "pill.html", [
            episode_state_changed("slow_thinking"),
            step_telemetry(2, "native", 1450, diff_ratio=0.0310,
                           short_plan=SLOW_SHORT_PLAN,
                           routing=make_routing(escalations_used=1, stall_count=1)),
        ])
        self.capture_pill("pill_confirm.png", "pill.html", [
            safety_confirm_requested("Risky click: Send button", "Send button"),
        ])
        self.capture_pill("pill_takeover.png", "pill.html", [
            takeover_detected(delta_px=42),
            episode_state_changed("paused_takeover"),
        ])
        self.capture_pill("pill_sentinel.png", "pill.html?sentinel=1", [],
                          verify=self._verify_sentinel)
        self.capture_overlay()
        self.capture_debug()


# ------------------------------------------------------------------ self-test

def _synthetic_png(width: int = 480, height: int = 140) -> bytes:
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return PNG_SIGNATURE + struct.pack(">I", len(ihdr)) + b"IHDR" + ihdr + b"\x00\x00\x00\x00"


def run_self_test() -> int:
    failures: list[str] = []

    def check(name: str, condition: bool, detail: str = "") -> None:
        if condition:
            print(f"  ok {name}")
        else:
            failures.append(name)
            print(f"  FAIL {name} {detail}")

    print("self-test: WebSocket frame encoding/decoding")
    for payload, label in [(b"", "empty"), (b"hello", "short"),
                           (b"x" * 200, "126-byte header"),
                           (b"y" * 70000, "127-byte header")]:
        for masked in (False, True):
            frame = encode_ws_frame(payload, opcode=0x1,
                                    mask_key=b"\x01\x02\x03\x04" if masked else None)
            fin, opcode, decoded, consumed = decode_ws_frame(frame)
            check(f"roundtrip {label} masked={masked}",
                  fin and opcode == 0x1 and decoded == payload and consumed == len(frame),
                  f"got fin={fin} opcode={opcode} len={len(decoded)} consumed={consumed}")
    fin, opcode, _, _ = decode_ws_frame(encode_ws_frame(b"frag", opcode=0x1, fin=False))
    check("fragmented fin flag", not fin and opcode == 0x1)
    try:
        decode_ws_frame(b"\x81")
        check("truncated frame raises", False)
    except ValueError:
        check("truncated frame raises", True)
    try:
        encode_ws_frame(b"x", mask_key=b"\x01\x02")
        check("short mask_key raises", False)
    except ValueError:
        check("short mask_key raises", True)

    print("self-test: event payload construction")
    fast = step_telemetry(1, "fast", 482)
    check("fast telemetry route/rtt", fast["route"] == "fast" and fast["rtt_ms"] == 482)
    check("fast telemetry shape", fast["type"] == "step_telemetry" and "routing" in fast
          and fast["actions"] == [])
    slow = step_telemetry(2, "native", 1450, short_plan=SLOW_SHORT_PLAN)
    check("slow telemetry short_plan", slow["route"] == "native"
          and slow["short_plan"] == SLOW_SHORT_PLAN)
    check("slow short_plan text", SLOW_SHORT_PLAN ==
          "Stall detected on decoy; clicking Real Unlock button.")
    state = episode_state_changed("fast_acting")
    check("episode_state_changed", state["type"] == "episode_state_changed"
          and state["state"] == "fast_acting" and state["mode"] == "skycua_dual")
    confirm = safety_confirm_requested("Risky click: Send button", "Send button")
    check("safety_confirm_requested", confirm["type"] == "safety_confirm_requested"
          and "Risky click: Send button" in confirm["reason"]
          and confirm["timeout_secs"] == 60)
    takeover = takeover_detected(delta_px=42)
    check("takeover_detected", takeover["type"] == "takeover_detected"
          and takeover["delta_px"] == 42)
    click = overlay_action({"kind": "click", "point": [0.35, 0.45]}, "fast",
                           from_x=0.15, from_y=0.75)
    check("overlay fast click", click["route"] == "fast" and click["action"]["kind"] == "click"
          and click["action"]["point"] == [0.35, 0.45])
    drag = overlay_action({"kind": "drag", "point": [0.55, 0.35],
                           "end_point": [0.85, 0.65]}, "native")
    check("overlay slow drag", drag["route"] == "native"
          and drag["action"]["end_point"] == [0.85, 0.65])
    routing = make_routing(stall_detected=True, stall_count=3)
    check("routing defaults + override", routing["stall_detected"] is True
          and routing["stall_count"] == 3 and routing["same_frame_count"] == 0)
    expr = dispatch_expression(fast)
    check("dispatch expression", expr.startswith("window.__HELLO_DISPATCH_EVENT__(")
          and '"route": "fast"' in expr)
    check("expected screenshots", len(EXPECTED_SCREENSHOTS) == 8
          and EXPECTED_SCREENSHOTS[-1] == "debug_telemetry.png")

    print("self-test: PNG header validation")
    check("valid PNG dims", validate_png(_synthetic_png(480, 140)) == (480, 140))
    check("valid PNG dims 2", validate_png(_synthetic_png(1280, 720)) == (1280, 720))
    for name, bad in [("bad signature", b"\x00" + _synthetic_png()[1:]),
                      ("truncated", _synthetic_png()[:20]),
                      ("missing IHDR", _synthetic_png()[:12] + b"XXXX" + _synthetic_png()[16:])]:
        try:
            validate_png(bad)
            check(f"PNG {name} raises", False)
        except ValueError:
            check(f"PNG {name} raises", True)

    print("self-test: " + ("FAILED: " + ", ".join(failures) if failures else "all checks passed"))
    return 1 if failures else 0


# ----------------------------------------------------------------------- main

def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="UI visual-state screenshot harness")
    parser.add_argument("--artifacts", default="test-artifacts/ui-states",
                        help="output directory for PNGs (default: %(default)s)")
    parser.add_argument("--dist", default=None,
                        help="built UI directory (default: <repo>/ui/dist)")
    parser.add_argument("--chrome-bin", default=None,
                        help="Chrome/Chromium binary (default: $CHROME_BIN or PATH)")
    parser.add_argument("--timeout", type=float, default=30.0)
    parser.add_argument("--self-test", action="store_true",
                        help="test pure helpers only; no Chrome required")
    args = parser.parse_args(argv)
    if args.self_test:
        return run_self_test()
    dist_dir = Path(args.dist) if args.dist else \
        Path(__file__).resolve().parent.parent / "ui" / "dist"
    try:
        chrome = find_chrome(args.chrome_bin)
        print(f"chrome: {chrome}")
        print(f"dist: {dist_dir}")
        print(f"artifacts: {args.artifacts}")
        with VisualHarness(dist_dir, Path(args.artifacts), chrome,
                           timeout=args.timeout) as harness:
            harness.run_all()
    except VisualCheckError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2
    if harness.failures:
        print(f"FAILED ({len(harness.failures)} verification(s)):", file=sys.stderr)
        for failure in harness.failures:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print(f"all {len(EXPECTED_SCREENSHOTS)} visual states captured, verifications passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())