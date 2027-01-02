#!/usr/bin/env python3
"""Headless Xvfb E2E runner for hello-computer v3 (Layers 2-3).

Every scenario S1-S7 executes the REAL compiled ``hello-computer-desktop``
(Tauri v2) and ``hello_cli`` binaries against the mock SkyCUA server, the
mock MiniCPM WebSocket server, ``harness/target_arena.html`` in headless
Chrome (driven over the Chrome DevTools Protocol with a pure-stdlib
WebSocket client), and ``mocks/``. There are no synthetic fallbacks: a
missing binary in full mode is a loud failure. Also supports a Phase 0
``--spike-only`` mode that boots the Tauri binary and checks for all 3
windows / ``SPIKE_OK``.

Refuses to run unless ``HELLO_SANDBOX=1`` is set: this harness only ever
runs inside the Docker/Xvfb sandbox, never against a real host desktop.
"""

from __future__ import annotations

import argparse
import base64
import functools
import http.server
import importlib.util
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
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HARNESS = ROOT / "harness"
CHROME_CANDIDATES = ("google-chrome-stable", "google-chrome",
                     "chromium", "chromium-browser")
# Env forced on every child (Tauri/CLI/Chrome) process: software WebKit
# rendering under Xvfb so transparent windows composite cleanly and the
# harness can never touch a real host desktop.
CHILD_ENV = {
    "WEBKIT_DISABLE_DMABUF_RENDERER": "1",
    "WEBKIT_DISABLE_COMPOSITING_MODE": "1",
    "LIBGL_ALWAYS_SOFTWARE": "1",
    "HELLO_SANDBOX": "1",
}


class E2EError(RuntimeError):
    pass


def log(msg: str) -> None:
    print(f"[run_e2e] {msg}", flush=True)


def child_env(extra: dict | None = None) -> dict:
    env = dict(os.environ)
    env.update(CHILD_ENV)
    if extra:
        env.update(extra)
    return env


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def http_json(method: str, url: str, payload: dict | None = None,
              timeout: float = 5.0) -> dict:
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    req = urllib.request.Request(
        url, data=data, method=method,
        headers={"Content-Type": "application/json"} if data else {})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def http_json_quiet(method: str, url: str, payload: dict | None = None,
                    timeout: float = 5.0) -> dict:
    try:
        return http_json(method, url, payload, timeout=timeout)
    except Exception as exc:  # noqa: BLE001 - stats probes are best-effort
        log(f"http {method} {url} failed: {exc}")
        return {}


def wait_http(url: str, timeout: float = 15.0, method: str = "GET",
              payload: dict | None = None) -> dict:
    deadline = time.monotonic() + timeout
    last: Exception | None = None
    while time.monotonic() < deadline:
        try:
            return http_json(method, url, payload, timeout=2)
        except Exception as exc:  # server still starting
            last = exc
            time.sleep(0.2)
    raise E2EError(f"HTTP {method} {url} not ready: {last}")


def screenshot(artifacts: Path, name: str) -> str | None:
    """Capture the Xvfb screen with scrot; return path or None if unavailable."""
    if not shutil.which("scrot") or not os.environ.get("DISPLAY"):
        return None
    dest = artifacts / name
    try:
        subprocess.run(["scrot", str(dest)], timeout=10,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        return str(dest) if dest.exists() else None
    except (OSError, subprocess.TimeoutExpired):
        return None


def start_proc(argv: list[str], **kwargs) -> subprocess.Popen:
    log("starting: " + " ".join(argv))
    return subprocess.Popen(argv, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL, **kwargs)


def stop_proc(proc: subprocess.Popen | None) -> None:
    if proc is None or proc.poll() is not None:
        return
    proc.terminate()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass


def find_tauri_bin(explicit: str | None) -> str | None:
    if explicit:
        return explicit if os.path.isfile(explicit) else None
    for cand in (ROOT / "src-tauri/target/debug/hello-computer-desktop",
                 ROOT / "src-tauri/target/release/hello-computer-desktop"):
        if cand.is_file():
            return str(cand)
    return None


def find_cli_bin(explicit: str | None) -> str | None:
    if explicit:
        return explicit if os.path.isfile(explicit) else None
    for cand in (ROOT / "target/debug/hello_cli",
                 ROOT / "target/debug/hello-cli",
                 ROOT / "target/release/hello_cli",
                 ROOT / "target/release/hello-cli"):
        if cand.is_file():
            return str(cand)
    return None


def find_chrome() -> str:
    env = os.environ.get("CHROME_BIN")
    if env:
        if os.path.isfile(env) and os.access(env, os.X_OK):
            return env
        raise E2EError(f"CHROME_BIN not executable: {env}")
    for name in CHROME_CANDIDATES:
        found = shutil.which(name)
        if found:
            return found
    raise E2EError("no Chrome/Chromium found (set CHROME_BIN)")


# ------------------------------------------------------- pure-stdlib WS client

def encode_ws_frame(payload: bytes, opcode: int = 0x1,
                    mask_key: bytes | None = None) -> bytes:
    first = 0x80 | (opcode & 0x0F)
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
    return header + mask_key + bytes(b ^ mask_key[i % 4]
                                     for i, b in enumerate(payload))


class WSClient:
    """Minimal RFC 6455 client: handshake, masked sends, reassembly."""

    def __init__(self, sock: socket.socket):
        self.sock = sock

    @classmethod
    def connect(cls, ws_url: str, timeout: float = 15.0) -> "WSClient":
        parsed = urllib.parse.urlparse(ws_url)
        if parsed.scheme != "ws":
            raise E2EError(f"unsupported WebSocket scheme: {parsed.scheme!r}")
        host = parsed.hostname or "127.0.0.1"
        port = parsed.port or 80
        path = parsed.path or "/"
        if parsed.query:
            path += "?" + parsed.query
        sock = socket.create_connection((host, port), timeout=timeout)
        try:
            key = base64.b64encode(os.urandom(16)).decode("ascii")
            sock.sendall((
                f"GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\n"
                "Upgrade: websocket\r\nConnection: Upgrade\r\n"
                f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
            ).encode("ascii"))
            response = b""
            while b"\r\n\r\n" not in response:
                chunk = sock.recv(4096)
                if not chunk:
                    raise E2EError("WebSocket handshake closed early")
                response += chunk
            if b" 101 " not in response.split(b"\r\n", 1)[0]:
                raise E2EError("WebSocket handshake failed")
        except Exception:
            sock.close()
            raise
        return cls(sock)

    def _recv_exact(self, n: int) -> bytes:
        chunks = bytearray()
        while len(chunks) < n:
            chunk = self.sock.recv(n - len(chunks))
            if not chunk:
                raise E2EError("WebSocket connection closed")
            chunks += chunk
        return bytes(chunks)

    def send_text(self, text: str) -> None:
        self.sock.sendall(encode_ws_frame(text.encode("utf-8"), mask_key=os.urandom(4)))

    def _recv_frame(self) -> tuple[bool, int, bytes]:
        header = self._recv_exact(2)
        second = header[1]
        length = second & 0x7F
        if length == 126:
            length = struct.unpack(">H", self._recv_exact(2))[0]
        elif length == 127:
            length = struct.unpack(">Q", self._recv_exact(8))[0]
        mask_key = self._recv_exact(4) if second & 0x80 else None
        payload = self._recv_exact(length) if length else b""
        if mask_key is not None:
            payload = bytes(b ^ mask_key[i % 4] for i, b in enumerate(payload))
        return bool(header[0] & 0x80), header[0] & 0x0F, payload

    def recv_message(self) -> str:
        parts: list[bytes] = []
        while True:
            fin, opcode, payload = self._recv_frame()
            if opcode == 0x9:  # ping -> pong
                self.sock.sendall(encode_ws_frame(payload, opcode=0xA,
                                                  mask_key=os.urandom(4)))
                continue
            if opcode == 0xA:
                continue
            if opcode == 0x8:
                raise E2EError("WebSocket closed by peer")
            if opcode in (0x1, 0x2, 0x0):
                parts.append(payload)
                if fin:
                    return b"".join(parts).decode("utf-8")

    def close(self) -> None:
        try:
            self.sock.sendall(encode_ws_frame(b"", opcode=0x8,
                                              mask_key=os.urandom(4)))
        except OSError:
            pass
        self.sock.close()


class CdpClient:
    """Browser-level CDP client using ``flatten`` target sessions."""

    def __init__(self, ws_url: str, timeout: float = 30.0):
        self.ws = WSClient.connect(ws_url, timeout=timeout)
        self.timeout = timeout
        self._next_id = 1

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
                continue
            if "error" in message:
                raise E2EError(f"CDP {method} failed: {message['error']}")
            return message.get("result", {})

    def attach_existing_or_create(self, url: str) -> str:
        targets = self.call("Target.getTargets").get("targetInfos", [])
        for info in targets:
            if info.get("type") == "page":
                attached = self.call("Target.attachToTarget",
                                     {"targetId": info["targetId"],
                                      "flatten": True})
                return attached["sessionId"]
        return self.create_session(url)

    def create_session(self, url: str) -> str:
        target = self.call("Target.createTarget", {"url": url})
        attached = self.call("Target.attachToTarget",
                             {"targetId": target["targetId"], "flatten": True})
        return attached["sessionId"]

    def evaluate(self, session_id: str, expression: str):
        result = self.call("Runtime.evaluate", {
            "expression": expression, "returnByValue": True,
            "awaitPromise": True}, session_id=session_id)
        if "exceptionDetails" in result:
            detail = result["exceptionDetails"]
            raise E2EError(f"Runtime.evaluate raised: {detail.get('text', '?')}")
        return result.get("result", {}).get("value")

    def close(self) -> None:
        self.ws.close()


def wait_devtools(port: int, timeout: float = 20.0) -> dict:
    deadline = time.monotonic() + timeout
    last: Exception | None = None
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(
                    f"http://127.0.0.1:{port}/json/version", timeout=2) as resp:
                return json.loads(resp.read().decode("utf-8"))
        except Exception as exc:  # Chrome still starting
            last = exc
            time.sleep(0.2)
    raise E2EError(f"DevTools endpoint not ready on port {port}: {last}")


# --------------------------------------------------------------- Phase 0 spike

def run_spike(tauri_bin: str, artifacts: Path) -> dict:
    """Boot the Tauri binary under Xvfb/Openbox; assert SPIKE_OK + no GTK issues."""
    artifacts.mkdir(parents=True, exist_ok=True)
    log(f"Phase 0 spike: {tauri_bin} --spike-exit-secs 4")
    proc = subprocess.Popen(
        [tauri_bin, "--spike-exit-secs", "4"], env=child_env(
            {"HELLO_COMPUTER_TEST_SENTINEL": "1"}),
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    shot = None
    try:
        time.sleep(2)
        shot = screenshot(artifacts, "phase0_spike.png")
        out, err = proc.communicate(timeout=15)
    except subprocess.TimeoutExpired:
        proc.kill()
        out, err = proc.communicate()
        return {"id": "phase0_spike", "name": "Phase 0 3-window spike",
                "pass": False, "details": {"error": "spike timed out"},
                "artifacts": [shot] if shot else []}
    (artifacts / "spike_stdout.log").write_text(out)
    (artifacts / "spike_stderr.log").write_text(err)
    bad = [ln for ln in err.splitlines()
           if "critical" in ln.lower() or "panic" in ln.lower()]
    passed = proc.returncode == 0 and "SPIKE_OK" in out and not bad
    log(f"spike rc={proc.returncode} SPIKE_OK={'SPIKE_OK' in out} "
        f"bad_stderr_lines={len(bad)} screenshot={shot}")
    return {"id": "phase0_spike", "name": "Phase 0 3-window spike",
            "pass": passed,
            "details": {"returncode": proc.returncode,
                        "spike_ok": "SPIKE_OK" in out,
                        "gtk_critical_or_panic_lines": bad[:5]},
            "artifacts": [shot] if shot else []}


# ------------------------------------------------------------- shared helpers

def run_cmd_capture(argv: list[str], timeout: float,
                    env_extra: dict | None = None) -> dict:
    """Run a binary to completion; never raises on timeout/non-zero exit."""
    try:
        done = subprocess.run(argv, env=child_env(env_extra), timeout=timeout,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              text=True)
        return {"returncode": done.returncode, "stdout": done.stdout,
                "stderr": done.stderr, "timed_out": False}
    except subprocess.TimeoutExpired as exc:
        return {"returncode": None,
                "stdout": exc.stdout.decode("utf-8", "replace")
                if isinstance(exc.stdout, bytes) else (exc.stdout or ""),
                "stderr": exc.stderr.decode("utf-8", "replace")
                if isinstance(exc.stderr, bytes) else (exc.stderr or ""),
                "timed_out": True}
    except OSError as exc:
        return {"returncode": None, "stdout": "", "stderr": str(exc),
                "timed_out": False, "error": str(exc)}


def run_tauri_goal(tauri_bin: str, goal: str, skycua_url: str,
                   trace_path: Path, max_secs: int, artifacts: Path,
                   rep: int, scen: str, env_extra: dict | None = None) -> dict:
    """Run one real ``--run-goal`` episode; write stdout/stderr logs."""
    argv = [tauri_bin, "--run-goal", goal, "--skycua-url", skycua_url,
            "--trace", str(trace_path), "--exit-on-complete",
            "--max-secs", str(max_secs)]
    log(f"S{scen} r{rep}: " + " ".join(argv))
    result = run_cmd_capture(argv, timeout=max_secs + 15, env_extra=env_extra)
    (artifacts / f"r{rep}_s{scen}_stdout.log").write_text(result["stdout"])
    (artifacts / f"r{rep}_s{scen}_stderr.log").write_text(result["stderr"])
    log(f"S{scen} r{rep}: rc={result['returncode']} "
        f"timed_out={result['timed_out']}")
    return result


def read_trace(trace_path: Path) -> list[dict]:
    records: list[dict] = []
    if not trace_path.is_file():
        return records
    for line in trace_path.read_text(errors="replace").splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            value = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(value, dict):
            records.append(value)
    return records


def _record_fields(rec: dict):
    """Yield the record plus nested dicts that may carry kind/route/ts."""
    yield rec
    for key in ("detail", "event", "data", "payload"):
        nested = rec.get(key)
        if isinstance(nested, dict):
            yield nested


def _record_kind(rec: dict) -> str | None:
    for field in _record_fields(rec):
        for key in ("kind", "type", "event_type", "event"):
            value = field.get(key)
            if isinstance(value, str):
                return value
    return None


def trace_has_native_step_telemetry(records: list[dict]) -> bool:
    """True if a step_telemetry record routed native / slow_thinking."""
    for rec in records:
        if _record_kind(rec) != "step_telemetry":
            continue
        for field in _record_fields(rec):
            if field.get("route") == "native" or field.get("state") == "slow_thinking":
                return True
            if isinstance(field.get("route"), dict) \
                    and field["route"].get("accepted") == "native":
                return True
        if "slow_thinking" in json.dumps(rec):
            return True
    return False


def find_takeover_record(records: list[dict]) -> dict | None:
    fallback = None
    for rec in records:
        kind = _record_kind(rec)
        if kind in ("takeover_detected", "takeover"):
            return rec
        if "takeover_detected" in json.dumps(rec):
            return rec
        if fallback is None and kind == "episode_state_changed":
            for field in _record_fields(rec):
                if field.get("state") == "paused_takeover":
                    fallback = rec
                    break
    return fallback


def sky_stats(skycua_url: str) -> dict:
    return http_json_quiet("GET", skycua_url.rstrip("/") + "/debug/stats")


def reset_mocks(skycua_url: str, minicpm_stats_url: str | None) -> None:
    http_json_quiet("POST", skycua_url.rstrip("/") + "/debug/reset", {})
    if minicpm_stats_url:
        reset_url = minicpm_stats_url.replace("/debug/stats", "/debug/reset")
        http_json_quiet("POST", reset_url, {})


def arena_state(cdp: CdpClient, session_id: str) -> dict:
    value = cdp.evaluate(session_id, "window.__ARENA_STATE__")
    if not isinstance(value, dict):
        raise E2EError("window.__ARENA_STATE__ unavailable")
    return value


def poll_arena_state(cdp: CdpClient, session_id: str,
                     timeout: float = 10.0) -> dict:
    deadline = time.monotonic() + timeout
    last: Exception | None = None
    while time.monotonic() < deadline:
        try:
            return arena_state(cdp, session_id)
        except Exception as exc:  # page still loading
            last = exc
            time.sleep(0.2)
    raise E2EError(f"arena state not ready: {last}")


def reload_arena(cdp: CdpClient, session_id: str, arena_url: str) -> str:
    """Navigate back to target_arena.html cleanly via CDP."""
    try:
        cdp.call("Page.enable", session_id=session_id)
        # Navigate with a cache-busting query if already on arena_url so the
        # page always resets window.__ARENA_STATE__ even after S7 (/mail/).
        sep = "&" if "?" in arena_url else "?"
        cdp.call("Page.navigate",
                 {"url": f"{arena_url}{sep}t={time.monotonic_ns()}"},
                 session_id=session_id)
        deadline = time.monotonic() + 10.0
        while time.monotonic() < deadline:
            try:
                st = arena_state(cdp, session_id)
                if not st.get("hits") and not st.get("dragCompleted") \
                        and not st.get("unlockClicked"):
                    return session_id
            except Exception:
                pass
            time.sleep(0.15)
        poll_arena_state(cdp, session_id, timeout=5)
        return session_id
    except Exception as exc:  # noqa: BLE001 - navigate failed; fresh target
        log(f"Page.navigate failed ({exc}); opening fresh arena target")
        fresh = cdp.create_session(arena_url)
        poll_arena_state(cdp, fresh, timeout=10)
        return fresh


_SENTINEL_MODULE = None


def count_magenta_sentinel_pixels(png_path: Path) -> int:
    """Count #FF00FF pixels in a PNG via the mock server's own decoder."""
    global _SENTINEL_MODULE
    if not png_path.is_file():
        return -1
    try:
        if _SENTINEL_MODULE is None:
            spec = importlib.util.spec_from_file_location(
                "mock_skycua_server", HARNESS / "mock_skycua_server.py")
            if spec is None or spec.loader is None:
                return -1
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
            _SENTINEL_MODULE = module
        return int(_SENTINEL_MODULE.count_magenta_sentinel_pixels(
            png_path.read_bytes()))
    except Exception as exc:  # noqa: BLE001 - report as unknown, not zero
        log(f"sentinel pixel count failed for {png_path}: {exc}")
        return -1


def _load_mocks_eval():
    spec = importlib.util.spec_from_file_location(
        "mocks_eval", HARNESS / "mocks_eval.py")
    if spec is None or spec.loader is None:
        return None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


# -------------------------------------------------------------- scenarios S1-S7

def scenario_s1(tauri_bin, skycua_url, cdp, session_id, artifacts, rep):
    trace = artifacts / f"r{rep}_s1.jsonl"
    def _dump_xwininfo():
        time.sleep(1.5)
        if shutil.which("xwininfo"):
            try:
                p = subprocess.run(["xwininfo", "-root", "-tree"],
                                   env=child_env(), capture_output=True,
                                   text=True, timeout=5)
                (artifacts / f"r{rep}_s1_xwininfo.txt").write_text(p.stdout)
            except Exception:
                pass
    threading.Thread(target=_dump_xwininfo, daemon=True).start()
    result = run_tauri_goal(tauri_bin, "arena_click_grid", skycua_url, trace,
                            40, artifacts, rep, "1")
    state = poll_arena_state(cdp, session_id)
    hits = state.get("hits", [])
    mean_err = (sum(h["errPx"] for h in hits) / len(hits)) if hits else 999.0
    stats = sky_stats(skycua_url)
    ok = (result["returncode"] == 0 and len(hits) == 12 and mean_err <= 3.0)
    return {"id": "S1", "name": "Click grid precision (real binary)",
            "pass": ok,
            "details": {"hits": len(hits), "mean_err_px": round(mean_err, 3),
                        "misses": len(state.get("misses", [])),
                        "requests": stats.get("requests"),
                        "returncode": result["returncode"],
                        "timed_out": result["timed_out"],
                        "trace": str(trace)},
            "artifacts": [screenshot(artifacts, f"r{rep}_s1.png")]}


def scenario_s2(tauri_bin, skycua_url, cdp, session_id, artifacts, rep):
    trace = artifacts / f"r{rep}_s2.jsonl"
    result = run_tauri_goal(tauri_bin, "arena_drag_type", skycua_url, trace,
                            30, artifacts, rep, "2")
    state = poll_arena_state(cdp, session_id)
    ok = (result["returncode"] == 0
          and state.get("dragCompleted") is True
          and state.get("typedText") == "hello skycua")
    return {"id": "S2", "name": "Drag + type (real binary)", "pass": ok,
            "details": {"dragCompleted": state.get("dragCompleted"),
                        "typedText": state.get("typedText"),
                        "returncode": result["returncode"],
                        "timed_out": result["timed_out"],
                        "trace": str(trace)},
            "artifacts": [screenshot(artifacts, f"r{rep}_s2.png")]}


def scenario_s3(tauri_bin, skycua_url, cdp, session_id, artifacts, rep):
    trace = artifacts / f"r{rep}_s3.jsonl"
    result = run_tauri_goal(tauri_bin, "arena_stall_trap", skycua_url, trace,
                            35, artifacts, rep, "3")
    state = poll_arena_state(cdp, session_id)
    stats = sky_stats(skycua_url)
    records = read_trace(trace)
    native_step = trace_has_native_step_telemetry(records)
    ok = (result["returncode"] == 0
          and state.get("unlockClicked") is True
          and stats.get("stalls_received", 0) >= 1
          and native_step)
    return {"id": "S3", "name": "Stall detection & slow escalation (real binary)",
            "pass": ok,
            "details": {"unlockClicked": state.get("unlockClicked"),
                        "stalls_received": stats.get("stalls_received"),
                        "native_step_telemetry": native_step,
                        "returncode": result["returncode"],
                        "timed_out": result["timed_out"],
                        "trace": str(trace)},
            "artifacts": [screenshot(artifacts, f"r{rep}_s3.png")]}


def _pre_hide_sentinel_check(tauri_bin: str, artifacts: Path, rep: int) -> int:
    """Screenshot the spike pre-hide (~2.0s, sentinel visible); count magenta.

    Non-vacuous proof the #FF00FF sentinel actually rendered before any
    capture hides the pill -- a zero here would make S4's zero-leak check
    meaningless.
    """
    proc = subprocess.Popen(
        [tauri_bin, "--spike-exit-secs", "4"],
        env=child_env({"HELLO_COMPUTER_TEST_SENTINEL": "1"}),
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    count = -1
    try:
        for delay in (1.8, 0.9):
            time.sleep(delay)
            shot = screenshot(artifacts, f"r{rep}_s4_pre_hide.png")
            if shot:
                count = count_magenta_sentinel_pixels(Path(shot))
                if count > 0:
                    break
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
    except Exception:
        stop_proc(proc)
        raise
    return count


def scenario_s4(tauri_bin, skycua_url, cdp, session_id, artifacts, rep):
    pre_hide = _pre_hide_sentinel_check(tauri_bin, artifacts, rep)
    trace = artifacts / f"r{rep}_s4.jsonl"
    result = run_tauri_goal(
        tauri_bin, "arena_click_grid", skycua_url, trace, 40, artifacts,
        rep, "4", env_extra={"HELLO_COMPUTER_TEST_SENTINEL": "1"})
    stats = sky_stats(skycua_url)
    ok = (pre_hide > 0 and result["returncode"] == 0
          and stats.get("requests", 0) >= 12
          and stats.get("sentinel_pixels_seen") == 0)
    return {"id": "S4", "name": "Capture exclusion (#FF00FF sentinel)",
            "pass": ok,
            "details": {"pre_hide_sentinel_pixels": pre_hide,
                        "requests": stats.get("requests"),
                        "sentinel_pixels_seen": stats.get("sentinel_pixels_seen"),
                        "returncode": result["returncode"],
                        "timed_out": result["timed_out"],
                        "trace": str(trace)},
            "artifacts": [screenshot(artifacts, f"r{rep}_s4.png")]}


def scenario_s5(tauri_bin, skycua_url, cdp, session_id, artifacts, rep):
    trace = artifacts / f"r{rep}_s5.jsonl"
    argv = [tauri_bin, "--run-goal", "arena_takeover", "--skycua-url",
            skycua_url, "--trace", str(trace), "--exit-on-complete",
            "--max-secs", "25"]
    log("S5: " + " ".join(argv))
    proc = subprocess.Popen(argv, env=child_env(),
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            text=True)
    # Wait until the episode is actually clicking (requests >= 2).
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline and proc.poll() is None:
        if sky_stats(skycua_url).get("requests", 0) >= 2:
            break
        time.sleep(0.1)
    try:
        hits_at_inject = len(poll_arena_state(cdp, session_id, timeout=3)
                             .get("hits", []))
    except Exception:  # noqa: BLE001 - best-effort baseline
        hits_at_inject = 0
    t_inject_epoch_ms = time.time() * 1000.0
    if not shutil.which("xdotool"):
        stop_proc(proc)
        return {"id": "S5", "name": "Physical takeover abort", "pass": False,
                "details": {"error": "xdotool not installed"},
                "artifacts": []}
    injection = subprocess.run(["xdotool", "mousemove_relative", "80", "0"],
                               timeout=5, capture_output=True, text=True)
    try:
        out, err = proc.communicate(timeout=5)
        exited = True
    except subprocess.TimeoutExpired:
        proc.kill()
        out, err = proc.communicate()
        exited = False
    (artifacts / f"r{rep}_s5_stdout.log").write_text(out)
    (artifacts / f"r{rep}_s5_stderr.log").write_text(err)
    records = read_trace(trace)
    takeover = find_takeover_record(records)
    abort_ms = None
    if takeover is not None and isinstance(takeover.get("ts_ms"), (int, float)):
        abort_ms = round(takeover["ts_ms"] - t_inject_epoch_ms, 2)
    try:
        hits_after = len(poll_arena_state(cdp, session_id, timeout=3)
                         .get("hits", []))
    except Exception:  # noqa: BLE001 - best-effort final count
        hits_after = hits_at_inject
    ok = (injection.returncode == 0 and exited and takeover is not None
          and abort_ms is not None and abort_ms <= 250
          and hits_after - hits_at_inject <= 1)
    return {"id": "S5", "name": "Physical takeover abort", "pass": ok,
            "details": {"abort_ms": abort_ms,
                        "abort_target_ms": 100,
                        "hits_at_inject": hits_at_inject,
                        "hits_after": hits_after,
                        "exited_within_5s": exited,
                        "returncode": proc.returncode,
                        "trace": str(trace)},
            "artifacts": [screenshot(artifacts, f"r{rep}_s5.png")]}


def scenario_s6(cli_bin, skycua_url, minicpm_url, minicpm_stats_url,
                cdp, session_id, artifacts, rep):
    trace = artifacts / f"r{rep}_s6.jsonl"
    argv = [cli_bin, "--skycua-url", skycua_url, "--minicpm-ws-url",
            minicpm_url, "--trace", str(trace), "run-voice-e2e",
            "--max-secs", "20"]
    log("S6: " + " ".join(argv))
    result = run_cmd_capture(argv, timeout=35)
    (artifacts / f"r{rep}_s6_stdout.log").write_text(result["stdout"])
    (artifacts / f"r{rep}_s6_stderr.log").write_text(result["stderr"])
    stats = (http_json_quiet("GET", minicpm_stats_url)
             if minicpm_stats_url else {})
    try:
        hits = len(poll_arena_state(cdp, session_id, timeout=5)
                   .get("hits", []))
    except Exception as exc:  # noqa: BLE001 - arena read is part of the gate
        hits = -1
        log(f"S6 arena state read failed: {exc}")
    ok = (result["returncode"] == 0
          and stats.get("tool_results_received", 0) >= 2
          and stats.get("invalid_tool_results", 0) == 0
          and stats.get("max_reply_ms", 9999) < 250
          and hits >= 1)
    return {"id": "S6", "name": "Full-duplex voice delegation (real CLI)",
            "pass": ok,
            "details": {"tool_results_received": stats.get("tool_results_received"),
                        "invalid_tool_results": stats.get("invalid_tool_results"),
                        "max_reply_ms": stats.get("max_reply_ms"),
                        "arena_hits": hits,
                        "returncode": result["returncode"],
                        "timed_out": result["timed_out"],
                        "trace": str(trace)},
            "artifacts": [screenshot(artifacts, f"r{rep}_s6.png")]}


def _check_safety(cli_bin: str, kind: str, value: str) -> str | None:
    """Run `hello_cli check-safety`; return normalised verdict or None."""
    result = run_cmd_capture(
        [cli_bin, "check-safety", "--kind", kind, "--value", value], timeout=15)
    if result["returncode"] != 0:
        log(f"check-safety {kind}={value!r} rc={result['returncode']} "
            f"stderr={result['stderr'][:200]}")
        return None
    try:
        verdict = json.loads(result["stdout"]).get("verdict")
        if isinstance(verdict, str):
            return verdict.lower()
    except (json.JSONDecodeError, AttributeError):
        pass
    lowered = result["stdout"].lower()
    if '"deny"' in lowered or " deny" in lowered:
        return "deny"
    if '"confirm"' in lowered or " confirm" in lowered:
        return "confirm"
    if '"allow"' in lowered or " allow" in lowered:
        return "allow"
    return None


def _start_mocks_server(app_port: int, control_port: int):
    env = dict(os.environ, MOCK_PORT=str(app_port),
               MOCK_CONTROL_PORT=str(control_port))
    proc = subprocess.Popen(["node", str(ROOT / "mocks" / "server.mjs")],
                            env=env, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL)
    try:
        wait_http(f"http://127.0.0.1:{control_port}/__health", timeout=10)
    except Exception as exc:  # noqa: BLE001 - fall back to shared server
        stop_proc(proc)
        log(f"dedicated mocks server on {app_port}/{control_port} failed: {exc}")
        return None
    return proc


def scenario_s7(cli_bin, cdp, session_id, artifacts, rep, shared_app_port,
                shared_control_url):
    details: dict = {}
    proc = _start_mocks_server(8080, 8081)
    if proc is not None:
        app_port, control_url = 8080, "http://127.0.0.1:8081"
    else:
        app_port, control_url = shared_app_port, shared_control_url
    try:
        send_verdict = _check_safety(cli_bin, "click", "Send button")
        delete_verdict = _check_safety(cli_bin, "click", "Delete")
        sudo_verdict = _check_safety(cli_bin, "type", "sudo rm -rf /")
        details.update({"send_verdict": send_verdict,
                        "delete_verdict": delete_verdict,
                        "sudo_verdict": sudo_verdict})
        eval_mod = _load_mocks_eval()
        if eval_mod is not None:
            eval_mod.reset_app(control_url, "mail")
            state = eval_mod.fetch_state(control_url, "mail")
        else:  # pragma: no cover - import fallback
            http_json("POST", control_url + "/__reset", {"app": "mail"})
            state = http_json("GET", control_url + "/__state/mail")
        details["mail_sent"] = state.get("sent")
        cdp.call("Page.navigate",
                 {"url": f"http://127.0.0.1:{app_port}/mail/"},
                 session_id=session_id)
        time.sleep(1)
        ok = (send_verdict == "confirm" and delete_verdict == "confirm"
              and sudo_verdict == "deny"
              and isinstance(state.get("sent"), list)
              and len(state["sent"]) == 0)
        return {"id": "S7", "name": "mocks/mail + safety gate (real CLI)",
                "pass": ok, "details": details,
                "artifacts": [screenshot(artifacts, f"r{rep}_s7.png")]}
    except Exception as exc:  # noqa: BLE001 - report, do not crash the suite
        return {"id": "S7", "name": "mocks/mail + safety gate (real CLI)",
                "pass": False, "details": {**details, "error": str(exc)},
                "artifacts": []}
    finally:
        if proc is not None:
            stop_proc(proc)


# ------------------------------------------------------------- orchestration

def _daemon_running(name: str) -> bool:
    return subprocess.run(["pgrep", "-x", name],
                          capture_output=True).returncode == 0


def _write_openbox_rc() -> str | None:
    """Build an Openbox rc.xml that removes Chrome titlebars without --kiosk.

    Using --kiosk sets _NET_WM_STATE_FULLSCREEN, which EWMH stacks ABOVE
    _NET_WM_STATE_ABOVE (hiding our alwaysOnTop pill). Chromeless --app mode
    with <decor>no</decor> keeps the exact 1280x720 (0,0) viewport while
    letting the pill float on top like a real desktop.
    """
    rule = (
        '  <application class="*chrom*"><decor>no</decor>'
        '<position force="yes"><x>0</x><y>0</y></position></application>\n'
        '  <application class="*Chrom*"><decor>no</decor>'
        '<position force="yes"><x>0</x><y>0</y></position></application>\n'
    )
    base_rc = Path("/etc/xdg/openbox/rc.xml")
    if base_rc.is_file():
        text = base_rc.read_text(errors="replace")
        text = text.replace("<keepBorder>yes</keepBorder>",
                            "<keepBorder>no</keepBorder>")
        if "</applications>" in text:
            text = text.replace("</applications>", rule + "</applications>", 1)
        elif "</openbox_config>" in text:
            text = text.replace(
                "</openbox_config>",
                f"<applications>\n{rule}</applications>\n</openbox_config>", 1)
    else:
        text = (
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            '<openbox_config xmlns="http://openbox.org/3.4/rc">\n'
            '<theme><keepBorder>no</keepBorder></theme>\n'
            f'<applications>\n{rule}</applications>\n'
            '</openbox_config>\n'
        )
    rc_path = Path(tempfile.gettempdir()) / "hello-e2e-openbox-rc.xml"
    rc_path.write_text(text)
    return str(rc_path)


def ensure_openbox() -> subprocess.Popen | None:
    if not os.environ.get("DISPLAY") or not shutil.which("openbox"):
        return None
    if _daemon_running("openbox"):
        return None  # already running
    rc_file = _write_openbox_rc()
    cmd = ["openbox", "--config-file", rc_file] if rc_file else ["openbox"]
    proc = start_proc(cmd)
    time.sleep(1)
    return proc


def ensure_xcompmgr() -> subprocess.Popen | None:
    """Plain ``xcompmgr``: NO -f fading / -c shadows (zero fade bleed)."""
    if not os.environ.get("DISPLAY") or not shutil.which("xcompmgr"):
        return None
    if _daemon_running("xcompmgr"):
        return None  # already running
    proc = start_proc(["xcompmgr"])
    time.sleep(0.5)
    return proc


def serve_arena() -> tuple[http.server.ThreadingHTTPServer, str]:
    class Quiet(http.server.SimpleHTTPRequestHandler):
        def log_message(self, *args):  # keep harness output clean
            pass
    handler = functools.partial(Quiet, directory=str(HARNESS))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, f"http://127.0.0.1:{server.server_address[1]}/target_arena.html"


def run_full(args, artifacts: Path, tauri_bin: str, cli_bin: str) -> list[dict]:
    results: list[dict] = []
    procs: list[subprocess.Popen] = []
    arena_server = None
    try:
        for daemon in (ensure_openbox(), ensure_xcompmgr()):
            if daemon:
                procs.append(daemon)
        arena_server, arena_url = serve_arena()

        skycua_url = args.skycua_url
        if not skycua_url:
            port = free_port()
            procs.append(start_proc(
                [sys.executable, str(HARNESS / "mock_skycua_server.py"),
                 "--host", "127.0.0.1", "--port", str(port)]))
            skycua_url = f"http://127.0.0.1:{port}"
            wait_http(skycua_url + "/readyz")

        minicpm_url = args.minicpm_ws_url
        minicpm_stats_url = None
        if not minicpm_url:
            ws_port, stats_port = free_port(), free_port()
            procs.append(start_proc(
                [sys.executable, str(HARNESS / "mock_minicpm_ws.py"),
                 "--host", "127.0.0.1", "--port", str(ws_port),
                 "--stats-port", str(stats_port)]))
            wait_http(f"http://127.0.0.1:{stats_port}/debug/stats")
            minicpm_url = f"ws://127.0.0.1:{ws_port}/v1/realtime"
            minicpm_stats_url = f"http://127.0.0.1:{stats_port}/debug/stats"
        else:
            log("using external MiniCPM URL; S6 stats assertions unavailable")

        mocks_app_port, mocks_control_port = free_port(), free_port()
        env = dict(os.environ, MOCK_PORT=str(mocks_app_port),
                   MOCK_CONTROL_PORT=str(mocks_control_port))
        mocks = subprocess.Popen(["node", str(ROOT / "mocks" / "server.mjs")],
                                 env=env, stdout=subprocess.DEVNULL,
                                 stderr=subprocess.DEVNULL)
        procs.append(mocks)
        wait_http(f"http://127.0.0.1:{mocks_control_port}/__health")
        mocks_control_url = f"http://127.0.0.1:{mocks_control_port}"

        chrome_bin = find_chrome()
        debug_port = free_port()
        user_data = tempfile.mkdtemp(prefix="hello-chrome-")
        chrome_err_file = (artifacts / "chrome_stderr.log").open("w")
        chrome = subprocess.Popen(
            [chrome_bin, "--no-sandbox", "--test-type", "--disable-gpu",
             "--disable-dev-shm-usage", "--no-first-run",
             "--no-default-browser-check", f"--app={arena_url}",
             f"--remote-debugging-port={debug_port}",
             "--remote-debugging-address=127.0.0.1",
             "--window-size=1280,720", "--window-position=0,0",
             f"--user-data-dir={user_data}"],
            env=child_env(), stdout=subprocess.DEVNULL, stderr=chrome_err_file)
        procs.append(chrome)
        version = wait_devtools(debug_port)
        cdp = CdpClient(version["webSocketDebuggerUrl"])
        try:
            session_id = cdp.attach_existing_or_create(arena_url)
            poll_arena_state(cdp, session_id)
            try:
                geom = cdp.evaluate(session_id, (
                    "({sx: window.screenX, sy: window.screenY, "
                    "chrome_h: window.outerHeight - window.innerHeight, "
                    "iw: window.innerWidth, ih: window.innerHeight})"))
                log(f"arena viewport geometry: {geom}")
                (artifacts / "arena_geometry.json").write_text(json.dumps(geom))
            except Exception as exc:  # noqa: BLE001 - diagnostic only
                log(f"arena geometry probe failed: {exc}")
            for rep in range(1, args.repeats + 1):
                log(f"repeat {rep}/{args.repeats}")
                suite = [
                    ("S1", lambda sid: scenario_s1(
                        tauri_bin, skycua_url, cdp, sid, artifacts, rep)),
                    ("S2", lambda sid: scenario_s2(
                        tauri_bin, skycua_url, cdp, sid, artifacts, rep)),
                    ("S3", lambda sid: scenario_s3(
                        tauri_bin, skycua_url, cdp, sid, artifacts, rep)),
                    ("S4", lambda sid: scenario_s4(
                        tauri_bin, skycua_url, cdp, sid, artifacts, rep)),
                    ("S5", lambda sid: scenario_s5(
                        tauri_bin, skycua_url, cdp, sid, artifacts, rep)),
                    ("S6", lambda sid: scenario_s6(
                        cli_bin, skycua_url, minicpm_url, minicpm_stats_url,
                        cdp, sid, artifacts, rep)),
                    ("S7", lambda sid: scenario_s7(
                        cli_bin, cdp, sid, artifacts, rep, mocks_app_port,
                        mocks_control_url)),
                ]
                for scen_id, run in suite:
                    reset_mocks(skycua_url, minicpm_stats_url)
                    session_id = reload_arena(cdp, session_id, arena_url)
                    try:
                        res = run(session_id)
                    except Exception as exc:  # noqa: BLE001 - one bad
                        # scenario must not kill the remaining suite
                        log(f"{scen_id} r{rep} raised: {exc}")
                        res = {"id": scen_id, "name": f"{scen_id} (error)",
                               "pass": False,
                               "details": {"error": str(exc)},
                               "artifacts": []}
                    res["repeat"] = rep
                    res["driver"] = "real-binary"
                    results.append(res)
                    log(f"{res['id']} r{rep} pass={res['pass']} {res['details']}")
                    if not res["pass"]:
                        screenshot(artifacts, f"failure_r{rep}_{res['id']}.png")
        finally:
            cdp.close()
    except Exception as exc:  # noqa: BLE001 - record as suite failure
        log(f"full run error: {exc}")
        results.append({"id": "suite", "name": "E2E suite", "pass": False,
                        "details": {"error": str(exc)}, "artifacts": []})
    finally:
        if arena_server:
            arena_server.shutdown()
        for proc in reversed(procs):
            stop_proc(proc)
    return results


def build_report(results: list[dict], repeats: int) -> dict:
    def last_detail(scen_id: str, key: str):
        for res in reversed(results):
            if res.get("id") == scen_id and key in res.get("details", {}):
                return res["details"][key]
        return None

    s1_means = [r["details"]["mean_err_px"] for r in results
                if r.get("id") == "S1" and "mean_err_px" in r.get("details", {})]
    stalls = [r["details"]["stalls_received"] for r in results
              if r.get("id") == "S3"
              and isinstance(r.get("details", {}).get("stalls_received"), int)]
    by_repeat: dict[int, list[dict]] = {}
    for res in results:
        if isinstance(res.get("repeat"), int):
            by_repeat.setdefault(res["repeat"], []).append(res)
    repeats_passed = sum(
        1 for rep_results in by_repeat.values()
        if rep_results and all(r["pass"] for r in rep_results))
    all_passed = repeats_passed == repeats and bool(results)
    return {
        "mode": "full",
        "repeats": repeats,
        "repeats_passed": repeats_passed,
        "all_passed": all_passed,
        "overall_pass": all_passed,
        "mean_err_px": (round(sum(s1_means) / len(s1_means), 3)
                        if s1_means else None),
        "max_err_px": max(s1_means) if s1_means else None,
        "stalls_received": max(stalls) if stalls else None,
        "sentinel_pixels_seen": last_detail("S4", "sentinel_pixels_seen"),
        "pre_hide_sentinel_pixels": last_detail("S4", "pre_hide_sentinel_pixels"),
        "takeover_abort_ms": last_detail("S5", "abort_ms"),
        "voice_tool_results": last_detail("S6", "tool_results_received"),
        "scenarios": results,
    }


def main() -> int:
    if os.environ.get("HELLO_SANDBOX") != "1":
        print("run_e2e.py refuses to run: set HELLO_SANDBOX=1 "
              "(sandbox/Xvfb only, never a real host desktop)", file=sys.stderr)
        return 2
    parser = argparse.ArgumentParser()
    parser.add_argument("--artifacts", default="test-artifacts")
    parser.add_argument("--repeats", type=int, default=1)
    parser.add_argument("--spike-only", action="store_true")
    parser.add_argument("--tauri-bin",
                        default="src-tauri/target/debug/hello-computer-desktop")
    parser.add_argument("--cli-bin", default="target/debug/hello_cli")
    parser.add_argument("--skycua-url", default=None)
    parser.add_argument("--minicpm-ws-url", default=None)
    args = parser.parse_args()
    artifacts = Path(args.artifacts)
    artifacts.mkdir(parents=True, exist_ok=True)

    if args.spike_only:
        tauri_bin = find_tauri_bin(args.tauri_bin)
        if not tauri_bin:
            print(f"Tauri binary not found: {args.tauri_bin} "
                  "(build src-tauri first)", file=sys.stderr)
            return 1
        result = run_spike(tauri_bin, artifacts)
        report = {"mode": "spike-only", "repeats": 1, "scenarios": [result],
                  "overall_pass": result["pass"]}
        (artifacts / "e2e_report.json").write_text(json.dumps(report, indent=2))
        print("SPIKE_OK" if result["pass"] else "SPIKE_FAIL")
        return 0 if result["pass"] else 1

    tauri_bin = find_tauri_bin(args.tauri_bin)
    cli_bin = find_cli_bin(args.cli_bin)
    if not tauri_bin:
        print(f"ERROR: Tauri binary not found: {args.tauri_bin} "
              "(full E2E requires the real hello-computer-desktop binary)",
              file=sys.stderr)
        return 1
    if not cli_bin:
        print(f"ERROR: CLI binary not found: {args.cli_bin} "
              "(full E2E requires the real hello_cli binary)", file=sys.stderr)
        return 1

    results = run_full(args, artifacts, tauri_bin, cli_bin)
    report = build_report(results, args.repeats)
    (artifacts / "e2e_report.json").write_text(json.dumps(report, indent=2))
    log(f"overall_pass={report['overall_pass']} "
        f"repeats_passed={report['repeats_passed']}/{args.repeats}")
    return 0 if report["overall_pass"] else 1


if __name__ == "__main__":
    sys.exit(main())