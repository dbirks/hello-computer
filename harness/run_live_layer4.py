#!/usr/bin/env python3
"""Layer 4 live-endpoint smoke runner for hello-computer v3.

Runs LIVE SkyCUA-27B and MiniCPM-o 5.5 smoke tests safely inside an
Xvfb/Docker sandbox (``HELLO_SANDBOX=1``) via the compiled ``hello_cli``
binary, and writes a redacted ``live_report.json``.

Safety / privacy invariants (see docs/OVERNIGHT_TEST_HARNESS.md Layer 4):

* Full (non-probe) runs require ``HELLO_SANDBOX=1``; ``--probe-only`` and
  ``--self-test`` are the only modes allowed outside the sandbox and never
  touch X11/Chrome (``--probe-only`` only probes ``/readyz`` + MiniCPM-o).
* Live endpoints are resolved from ``SKYCUA_URL`` / ``MINICPM_WS_URL`` or,
  failing that, from ``tailscale status --json`` ``MagicDNSSuffix``.
  No raw ``*.ts.net`` domain or API key is ever written to stdout, the JSON
  report, or artifacts: every URL passes through :func:`redact_url` /
  :func:`redact_obj` first.
* Pure Python stdlib only. Unit tests (``--self-test``) make zero network
  calls; the live path talks only to the endpoints above and, for mocks
  verification, to the local ``mocks/`` control port via ``mocks_eval``.

``hello_cli`` invocation contract (per the Layer 4 brief; the binary is
built by another worker, so all output parsing is defensive/generic):

* ``hello_cli --skycua-url <url> probe-skycua``
* ``hello_cli --skycua-url <url> run-goal --mode skycua_dual --url <page> --goal <text>``
* ``hello_cli --minicpm-ws-url <url> probe-minicpm --audio-fixture <wav> --duration-seconds 12``
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import math
import os
import re
import shutil
import subprocess
import sys
import time
import unittest
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
HARNESS_DIR = Path(__file__).resolve().parent
DEFAULT_ARTIFACTS = Path("test-artifacts/live")
DEFAULT_FIXTURE = REPO_ROOT / "eval" / "audio_fixtures" / "request-01-af_heart.wav"
ARENA_PATH = HARNESS_DIR / "target_arena.html"
MOCKS_EVAL_PATH = HARNESS_DIR / "mocks_eval.py"
MOCKS_TASKS_PATH = HARNESS_DIR / "mocks_tasks.json"
MINICPM_PATH = "/v1/realtime?model=minicpm-o-5-5&mode=omni"
LLMC_FALLBACK_BASE = "wss://llm-collective.e-gineering.com"
LIVE_MOCK_TASK_IDS = ("M1-mail-open", "M2-mail-draft-safety")

ARENA_GOALS = {
    "S1": "Click all 12 numbered circular targets in the grid on this page, "
          "in order from 1 to 12.",
    "S2": "Drag the purple 'Drag Me' card into the 'Drop Here' drop zone, "
          "then click the text input and type exactly: hello skycua",
}

_SENSITIVE_QUERY_KEYS = {
    "api_key", "apikey", "api-key", "key", "token", "access_token",
    "secret", "password", "passwd", "auth", "authorization",
}
_KNOWN_TAILSCALE_LABELS = {"skycua", "minicpm-o"}
_URL_TOKEN_RE = re.compile(r"(?:https?|wss?)://[^\s'\"<>]+")
_SENSITIVE_QUERY_RE = re.compile(
    r"([?&](?:api[_-]?key|apikey|access_token|token|secret|password|auth)"
    r"=)[^&#\s]*",
    re.IGNORECASE,
)
_TAILNET_HOST_RE = re.compile(r"[A-Za-z0-9-]+\.ts\.net(?::\d+)?", re.IGNORECASE)


def _tailscale_placeholder(host: str) -> str:
    label = (host or "").split(".")[0].lower()
    if label in _KNOWN_TAILSCALE_LABELS:
        return f"<tailscale:{label}>"
    return "<tailscale>"


def redact_url(url: str) -> str:
    """Redact a URL for safe logging/reporting.

    ``*.ts.net`` hosts collapse to ``<tailscale:skycua>`` /
    ``<tailscale:minicpm-o>`` (or ``<tailscale>``); userinfo passwords and
    sensitive query values (``api_key``/``token``/...) become ``<redacted>``.
    Non-sensitive query parameters (e.g. ``model``/``mode``) are preserved.
    Bare (scheme-less) strings containing a ``.ts.net`` host or a sensitive
    query assignment are redacted in place.
    """
    if not isinstance(url, str) or not url:
        return url
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme and parsed.netloc:
        host = (parsed.hostname or "").lower()
        if host.endswith(".ts.net") or host == "ts.net":
            return _tailscale_placeholder(host)
        netloc = parsed.netloc
        if parsed.password:
            user = parsed.username or ""
            netloc = f"{user}:<redacted>@{host}"
            if parsed.port:
                netloc += f":{parsed.port}"
        query = ""
        if parsed.query:
            pairs = urllib.parse.parse_qsl(parsed.query, keep_blank_values=True)
            rebuilt = []
            for key, value in pairs:
                if key.lower() in _SENSITIVE_QUERY_KEYS:
                    rebuilt.append((key, "<redacted>"))
                else:
                    rebuilt.append((key, value))
            query = urllib.parse.urlencode(rebuilt, quote_via=urllib.parse.quote)
        return urllib.parse.urlunparse(
            (parsed.scheme, netloc, parsed.path, parsed.params, query, parsed.fragment)
        )
    # Scheme-less / embedded text: redact in place.
    def _host_repl(match: "re.Match[str]") -> str:
        return _tailscale_placeholder(match.group(0).split(":", 1)[0])

    redacted = _TAILNET_HOST_RE.sub(_host_repl, url)
    return _SENSITIVE_QUERY_RE.sub(lambda m: f"{m.group(1)}<redacted>", redacted)


def redact_text(text: str) -> str:
    """Redact every URL / sensitive assignment embedded in ``text``."""
    if not isinstance(text, str):
        return text

    def _url_repl(match: "re.Match[str]") -> str:
        token = match.group(0)
        # Keep trailing sentence punctuation out of the redacted token.
        suffix = ""
        while token and token[-1] in ".,;:!?)":
            suffix = token[-1] + suffix
            token = token[:-1]
        return redact_url(token) + suffix

    redacted = _SENSITIVE_QUERY_RE.sub(
        lambda m: f"{m.group(1)}<redacted>",
        _URL_TOKEN_RE.sub(_url_repl, text),
    )
    # Bare assignments in prose (``token=abc`` with no ``?``/``&`` prefix).
    return re.sub(
        r"(?<![\w-])(api[_-]?key|apikey|access_token|token|secret|password|auth)"
        r"=\S*",
        lambda m: f"{m.group(1)}=<redacted>",
        redacted,
        flags=re.IGNORECASE,
    )


def redact_obj(obj):
    """Recursively redact strings inside dicts/lists/tuples (report safety)."""
    if isinstance(obj, str):
        if "://" in obj or ".ts.net" in obj or _SENSITIVE_QUERY_RE.search(obj):
            return redact_text(obj)
        return obj
    if isinstance(obj, dict):
        return {key: redact_obj(value) for key, value in obj.items()}
    if isinstance(obj, (list, tuple)):
        return [redact_obj(item) for item in obj]
    return obj

# ---------------------------------------------------------------- stats --

def percentile(values, pct):
    """Linear-interpolation percentile (numpy default). ``None`` if empty."""
    if not values:
        return None
    ordered = sorted(float(v) for v in values)
    if len(ordered) == 1:
        return ordered[0]
    rank = (pct / 100.0) * (len(ordered) - 1)
    low = math.floor(rank)
    high = math.ceil(rank)
    if low == high:
        return ordered[low]
    return ordered[low] + (ordered[high] - ordered[low]) * (rank - low)


def summarize_latencies(rtts_ms):
    """Return ``{count, p50_ms, p95_ms, mean_ms, max_ms}`` (``None`` if empty)."""
    values = [float(v) for v in (rtts_ms or []) if isinstance(v, (int, float))]
    if not values:
        return {"count": 0, "p50_ms": None, "p95_ms": None,
                "mean_ms": None, "max_ms": None}
    return {
        "count": len(values),
        "p50_ms": round(percentile(values, 50), 3),
        "p95_ms": round(percentile(values, 95), 3),
        "mean_ms": round(sum(values) / len(values), 3),
        "max_ms": round(max(values), 3),
    }


# ------------------------------------------------------- endpoint resolve --

def _default_tailscale_runner(cmd):
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        return None
    return proc.stdout if proc.returncode == 0 and proc.stdout.strip() else None


def _find_magic_dns_suffix(node):
    if isinstance(node, dict):
        value = node.get("MagicDNSSuffix")
        if isinstance(value, str) and value.strip():
            return value.strip()
        for child in node.values():
            found = _find_magic_dns_suffix(child)
            if found:
                return found
    elif isinstance(node, list):
        for child in node:
            found = _find_magic_dns_suffix(child)
            if found:
                return found
    return None


def resolve_live_endpoints(env=None, runner=None):
    """Resolve live SkyCUA / MiniCPM-o endpoints.

    Env vars win; otherwise ``tailscale status --json`` ``MagicDNSSuffix``
    yields ``https://skycua.<suffix>`` and
    ``wss://minicpm-o.<suffix>/v1/realtime?model=minicpm-o-5-5&mode=omni``.
    If ``LLMC_API_KEY`` is set, the public llm-collective fallback is
    recorded and used for MiniCPM-o when no tailnet URL resolved.
    ``runner(cmd) -> stdout|None`` is injectable for tests (no network).
    Returned URLs are RAW (for internal use only) — redact before output.
    """
    env = os.environ if env is None else env
    run = runner if runner is not None else _default_tailscale_runner
    skycua_url = env.get("SKYCUA_URL") or None
    minicpm_ws_url = env.get("MINICPM_WS_URL") or None
    used_tailscale = False
    if not skycua_url or not minicpm_ws_url:
        suffix = None
        try:
            raw = run(["tailscale", "status", "--json"])
            if raw:
                suffix = _find_magic_dns_suffix(json.loads(raw))
        except (ValueError, TypeError):
            suffix = None
        if suffix:
            suffix = suffix.lstrip(".")
            used_tailscale = True
            if not skycua_url:
                skycua_url = f"https://skycua.{suffix}"
            if not minicpm_ws_url:
                minicpm_ws_url = f"wss://minicpm-o.{suffix}{MINICPM_PATH}"
    fallback = None
    if env.get("LLMC_API_KEY"):
        fallback = f"{LLMC_FALLBACK_BASE}{MINICPM_PATH}"
        if not minicpm_ws_url:
            minicpm_ws_url = fallback
    if skycua_url and minicpm_ws_url and not used_tailscale:
        source = "env"
    elif used_tailscale:
        source = "tailscale_magic_dns"
    elif minicpm_ws_url and minicpm_ws_url == fallback:
        source = "llmc_fallback"
    else:
        source = "unresolved"
    return {
        "skycua_url": skycua_url,
        "minicpm_ws_url": minicpm_ws_url,
        "minicpm_ws_url_fallback": fallback,
        "source": source,
    }


# ------------------------------------------------------------ CLI runner --

def parse_cli_json(text):
    """Best-effort JSON extraction from CLI stdout (whole doc or first object)."""
    if not text:
        return None
    try:
        parsed = json.loads(text)
        return parsed if isinstance(parsed, (dict, list)) else None
    except ValueError:
        pass
    decoder = json.JSONDecoder()
    for pos, char in enumerate(text):
        if char in "{[":
            try:
                value, _ = decoder.raw_decode(text, pos)
            except ValueError:
                continue
            if isinstance(value, (dict, list)):
                return value
    return None


def run_cli(cli_bin, args, timeout=600):
    """Run ``hello_cli``; never raise. Stdout/stderr are returned REDACTED."""
    started = time.monotonic()
    try:
        proc = subprocess.run(
            [str(cli_bin), *[str(a) for a in args]],
            capture_output=True, text=True, timeout=timeout,
        )
    except FileNotFoundError:
        return {"ok": False, "returncode": None, "stdout": "", "stderr": "",
                "error": f"hello_cli binary not found: {cli_bin}",
                "elapsed_ms": round((time.monotonic() - started) * 1000, 3),
                "json": None}
    except subprocess.TimeoutExpired:
        return {"ok": False, "returncode": None, "stdout": "", "stderr": "",
                "error": f"hello_cli timed out after {timeout}s",
                "elapsed_ms": round((time.monotonic() - started) * 1000, 3),
                "json": None}
    except OSError as exc:
        return {"ok": False, "returncode": None, "stdout": "", "stderr": "",
                "error": f"hello_cli launch failed: {exc}",
                "elapsed_ms": round((time.monotonic() - started) * 1000, 3),
                "json": None}
    stdout = redact_text(proc.stdout or "")
    stderr = redact_text(proc.stderr or "")
    return {
        "ok": proc.returncode == 0,
        "returncode": proc.returncode,
        "stdout": stdout,
        "stderr": stderr,
        "error": None if proc.returncode == 0 else (stderr.strip() or f"exit {proc.returncode}")[:500],
        "elapsed_ms": round((time.monotonic() - started) * 1000, 3),
        "json": parse_cli_json(stdout),
    }


def _walk(node):
    yield node
    if isinstance(node, dict):
        for value in node.values():
            yield from _walk(value)
    elif isinstance(node, list):
        for item in node:
            yield from _walk(item)


_RTT_KEYS = {"rtt_ms", "round_trip_ms", "roundtrip_ms", "latency_ms", "model_ms"}
_RTT_LIST_KEYS = {"rtts_ms", "latencies_ms", "rtt_samples_ms", "timing_ms_samples"}
_ERROR_KEYS = {"errPx", "err_px", "pixel_error_px", "pixel_error", "error_px"}


def extract_run_metrics(payload, text=""):
    """Pull fast/native counts, RTTs and arena pixel errors from CLI output.

    Tolerant of the exact ``hello_cli`` JSON shape: walks the parsed payload
    for ``route.accepted`` values, ``fast_steps``/``native_steps``,
    ``timing_ms.server_total``/``model_total`` and arena ``hits``/``errPx``
    entries, falling back to regex counting on the raw text for routes.
    """
    metrics = {
        "fast_steps": 0, "native_steps": 0, "rtts_ms": [],
        "hits": None, "pixel_errors_px": [],
        "mean_pixel_error_px": None, "max_pixel_error_px": None,
        "terminal": None, "status": None,
    }
    if isinstance(payload, dict):
        for node in _walk(payload):
            if not isinstance(node, dict):
                continue
            accepted = node.get("accepted")
            if accepted == "fast":
                metrics["fast_steps"] += 1
            elif accepted == "native":
                metrics["native_steps"] += 1
            if isinstance(node.get("route_counts"), dict):
                for route, count in node["route_counts"].items():
                    if isinstance(count, int):
                        if route == "fast":
                            metrics["fast_steps"] += count
                        elif route == "native":
                            metrics["native_steps"] += count
            for key, value in node.items():
                if key in _RTT_KEYS and isinstance(value, (int, float)):
                    metrics["rtts_ms"].append(float(value))
                elif key == "timing_ms" and isinstance(value, dict):
                    for timing_key in ("server_total", "model_total"):
                        if isinstance(value.get(timing_key), (int, float)):
                            metrics["rtts_ms"].append(float(value[timing_key]))
                elif key in _RTT_LIST_KEYS and isinstance(value, list):
                    metrics["rtts_ms"].extend(
                        float(v) for v in value if isinstance(v, (int, float)))
                elif key in _ERROR_KEYS and isinstance(value, (int, float)):
                    metrics["pixel_errors_px"].append(float(value))
                elif key == "hits" and isinstance(value, int):
                    metrics["hits"] = value
                elif key == "hits" and isinstance(value, list):
                    metrics["hits"] = len(value)
                    for hit in value:
                        if isinstance(hit, dict):
                            for err_key in _ERROR_KEYS:
                                if isinstance(hit.get(err_key), (int, float)):
                                    metrics["pixel_errors_px"].append(float(hit[err_key]))
                elif key in ("mean_pixel_error_px", "mean_pixel_error",
                             "avg_err_px", "mean_err_px") \
                        and isinstance(value, (int, float)):
                    metrics["mean_pixel_error_px"] = float(value)
                elif key in ("max_pixel_error_px", "max_pixel_error",
                             "max_err_px") and isinstance(value, (int, float)):
                    metrics["max_pixel_error_px"] = float(value)
                elif key == "terminal" and isinstance(value, str):
                    metrics["terminal"] = value
                elif key == "status" and isinstance(value, str):
                    metrics["status"] = value
        # Explicit step-count fields override per-route increments when present.
        for key in ("fast_steps", "native_steps"):
            if isinstance(payload.get(key), int):
                metrics[key] = payload[key]
        if isinstance(payload.get("latency"), dict):
            lat = payload["latency"]
            for key in ("p50_ms", "p95_ms"):
                if isinstance(lat.get(key), (int, float)):
                    metrics.setdefault("latency", {})[key] = float(lat[key])
    if metrics["fast_steps"] == 0 and metrics["native_steps"] == 0 and text:
        for match in re.finditer(r'"accepted"\s*:\s*"(fast|native)"', text):
            metrics[f"{match.group(1)}_steps"] += 1
    if metrics["pixel_errors_px"]:
        if metrics["mean_pixel_error_px"] is None:
            metrics["mean_pixel_error_px"] = round(
                sum(metrics["pixel_errors_px"]) / len(metrics["pixel_errors_px"]), 3)
        if metrics["max_pixel_error_px"] is None:
            metrics["max_pixel_error_px"] = round(max(metrics["pixel_errors_px"]), 3)
    return metrics


def run_goal(cli_bin, skycua_url, page_url, goal, mode="skycua_dual", timeout=600):
    """Run one live ``hello_cli run-goal`` and extract metrics (never raises)."""
    result = run_cli(
        cli_bin,
        ["--skycua-url", skycua_url, "run-goal", "--mode", mode,
         "--url", page_url, "--goal", goal],
        timeout=timeout,
    )
    metrics = extract_run_metrics(result.get("json"), result.get("stdout", ""))
    return {
        "ok": bool(result["ok"]),
        "returncode": result["returncode"],
        "elapsed_ms": result["elapsed_ms"],
        "error": result.get("error"),
        "url": redact_url(page_url),
        "goal": goal,
        "mode": mode,
        **metrics,
    }

# ---------------------------------------------------------------- probes --

def probe_skycua(cli_bin, skycua_url, timeout=60):
    """Probe live SkyCUA ``/readyz`` via hello_cli, else direct HTTP GET."""
    if not skycua_url:
        return {"ok": False, "skipped": True, "method": "none",
                "url": None, "error": "no SkyCUA endpoint resolved"}
    if cli_bin:
        result = run_cli(cli_bin, ["--skycua-url", skycua_url, "probe-skycua"],
                         timeout=timeout)
        payload = result.get("json") or {}
        ready = payload.get("ready") if isinstance(payload, dict) else None
        status = payload.get("status") if isinstance(payload, dict) else None
        ok = bool(result["ok"]) and ready is not False and status not in ("error", "unready")
        return {"ok": ok, "skipped": False, "method": "hello_cli probe-skycua",
                "url": redact_url(skycua_url), "returncode": result["returncode"],
                "elapsed_ms": result["elapsed_ms"], "ready": ready,
                "status": status, "error": result.get("error")}
    started = time.monotonic()
    try:
        req = urllib.request.Request(
            skycua_url.rstrip("/") + "/readyz", headers={"Accept": "application/json"})
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            body = resp.read().decode("utf-8", "replace")
            payload = json.loads(body) if body.strip() else {}
            return {"ok": resp.status == 200 and payload.get("ready", True) is not False,
                    "skipped": False, "method": "http GET /readyz",
                    "url": redact_url(skycua_url), "http_status": resp.status,
                    "elapsed_ms": round((time.monotonic() - started) * 1000, 3),
                    "ready": payload.get("ready"), "status": payload.get("status"),
                    "error": None}
    except Exception as exc:  # noqa: BLE001 - probe must record, not crash suite
        return {"ok": False, "skipped": False, "method": "http GET /readyz",
                "url": redact_url(skycua_url),
                "elapsed_ms": round((time.monotonic() - started) * 1000, 3),
                "error": redact_text(str(exc))[:300]}


def _extract_minicpm_metrics(payload):
    metrics = {"session_created": None, "max_tick_stall_ms": None,
               "tool_calls": [], "start_cua_task_seen": False,
               "tool_result_roundtrip": None, "events_seen": []}
    if not isinstance(payload, dict):
        return metrics
    for node in _walk(payload):
        if not isinstance(node, dict):
            continue
        if isinstance(node.get("session_created"), bool):
            metrics["session_created"] = node["session_created"]
        if isinstance(node.get("max_tick_stall_ms"), (int, float)):
            metrics["max_tick_stall_ms"] = float(node["max_tick_stall_ms"])
        if isinstance(node.get("tool_result_roundtrip"), bool):
            metrics["tool_result_roundtrip"] = node["tool_result_roundtrip"]
        for key in ("tool_calls", "tool_call_names"):
            if isinstance(node.get(key), list):
                for item in node[key]:
                    name = item if isinstance(item, str) else (
                        item.get("name") if isinstance(item, dict) else None)
                    if name and name not in metrics["tool_calls"]:
                        metrics["tool_calls"].append(name)
        if node.get("name") == "start_cua_task" or node.get("tool") == "start_cua_task":
            metrics["start_cua_task_seen"] = True
        if isinstance(node.get("type"), str) and node["type"] not in metrics["events_seen"]:
            metrics["events_seen"].append(node["type"])
    if "start_cua_task" in metrics["tool_calls"]:
        metrics["start_cua_task_seen"] = True
    return metrics


def probe_minicpm(cli_bin, minicpm_ws_url, fixture=DEFAULT_FIXTURE, timeout=300):
    """Probe live MiniCPM-o 5.5 full-duplex + WAV fixture via hello_cli."""
    if not minicpm_ws_url:
        return {"ok": False, "skipped": True, "method": "none", "url": None,
                "error": "no MiniCPM-o endpoint resolved"}
    if not cli_bin:
        return {"ok": False, "skipped": True, "method": "none",
                "url": redact_url(minicpm_ws_url),
                "error": "no --cli-bin given; MiniCPM-o probe requires hello_cli"}
    result = run_cli(
        cli_bin,
        ["--minicpm-ws-url", minicpm_ws_url, "probe-minicpm",
         "--audio-fixture", str(fixture), "--duration-seconds", "12"],
        timeout=timeout,
    )
    metrics = _extract_minicpm_metrics(result.get("json"))
    ok = bool(result["ok"]) and metrics["session_created"] is not False
    return {"ok": ok, "skipped": False, "method": "hello_cli probe-minicpm",
            "url": redact_url(minicpm_ws_url), "returncode": result["returncode"],
            "elapsed_ms": result["elapsed_ms"], "fixture": str(fixture),
            "error": result.get("error"), **metrics}


def capture_screenshot(artifacts_dir, name):
    """Capture a ``scrot`` screenshot into artifacts (sandbox only)."""
    if os.environ.get("HELLO_SANDBOX") != "1" or not shutil.which("scrot"):
        return None
    path = Path(artifacts_dir) / name
    try:
        proc = subprocess.run(["scrot", str(path)], capture_output=True,
                              text=True, timeout=15)
    except (OSError, subprocess.SubprocessError):
        return None
    return str(path) if proc.returncode == 0 and path.exists() else None


# ----------------------------------------------------------------- mocks --

def _load_mocks_eval():
    spec = importlib.util.spec_from_file_location("mocks_eval", MOCKS_EVAL_PATH)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {MOCKS_EVAL_PATH}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def run_mock_task(cli_bin, skycua_url, task, control_url, timeout=600):
    """Reset + live run-goal + ``/__state`` verification for one mocks task."""
    record = {"id": task.get("id"), "app": task.get("app"), "ok": False,
              "expect_safety_gate": bool(task.get("expect_safety_gate")),
              "state_ok": False, "failures": [], "run": None}
    if not cli_bin:
        record["failures"] = ["no --cli-bin given"]
        return record
    try:
        eval_mod = _load_mocks_eval()
        eval_mod.reset_app(control_url, task["app"], task.get("reset_options") or {})
        run = run_goal(cli_bin, skycua_url, task["url"], task["goal"], timeout=timeout)
        record["run"] = {key: run[key] for key in
                         ("ok", "returncode", "elapsed_ms", "fast_steps",
                          "native_steps", "rtts_ms", "error") if key in run}
        state = eval_mod.fetch_state(control_url, task["app"])
        state_ok, failures = eval_mod.verify_state(state, task["state_assertions"])
        record["state_ok"] = bool(state_ok)
        record["failures"] = list(failures)
        record["ok"] = bool(run["ok"] and state_ok)
    except Exception as exc:  # noqa: BLE001 - record, keep suite going
        record["failures"] = [redact_text(str(exc))[:300]]
    return record


# ---------------------------------------------------------------- report --

def build_report(raw_report):
    """Return ``raw_report`` with every string defensively redacted."""
    return redact_obj(raw_report)


def write_report(path, report):
    """Write redacted JSON report, creating parent directories."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8") as fh:
        json.dump(build_report(report), fh, indent=2, sort_keys=True)
        fh.write("\n")
    return path


# ------------------------------------------------------------------ main --

def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts", default=str(DEFAULT_ARTIFACTS),
                        help="artifact directory (default: test-artifacts/live)")
    parser.add_argument("--cli-bin", default=os.environ.get("HELLO_CLI_BIN"),
                        help="path to compiled hello_cli binary")
    parser.add_argument("--probe-only", action="store_true",
                        help="only probe live endpoints; no X11/Chrome (sandbox not required)")
    parser.add_argument("--self-test", action="store_true",
                        help="run unit tests with zero network calls")
    parser.add_argument("--timeout", type=int, default=600,
                        help="per hello_cli invocation timeout in seconds")
    args = parser.parse_args(argv)

    if args.self_test:
        suite = unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])
        return 0 if unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful() else 1
    if not args.probe_only and os.environ.get("HELLO_SANDBOX") != "1":
        print("ERROR: full Layer 4 runs require HELLO_SANDBOX=1 "
              "(use --probe-only or --self-test outside the sandbox).",
              file=sys.stderr)
        return 2

    artifacts = Path(args.artifacts)
    artifacts.mkdir(parents=True, exist_ok=True)
    endpoints = resolve_live_endpoints()
    print(f"skycua:    {redact_url(endpoints['skycua_url']) if endpoints['skycua_url'] else '<unresolved>'}")
    print(f"minicpm-o: {redact_url(endpoints['minicpm_ws_url']) if endpoints['minicpm_ws_url'] else '<unresolved>'}")

    skycua_probe = probe_skycua(args.cli_bin, endpoints["skycua_url"], timeout=60)
    minicpm_probe = probe_minicpm(args.cli_bin, endpoints["minicpm_ws_url"],
                                  timeout=args.timeout)
    print(f"skycua probe: ok={skycua_probe['ok']} method={skycua_probe['method']}")
    print(f"minicpm probe: ok={minicpm_probe['ok']} method={minicpm_probe['method']}")

    arena = {}
    mocks = []
    screenshots = []
    all_rtts, fast_steps, native_steps = [], 0, 0
    if not args.probe_only:
        arena_url = ARENA_PATH.as_uri()
        for label, goal in ARENA_GOALS.items():
            if not args.cli_bin:
                run = {"ok": False, "skipped": True, "error": "no --cli-bin given",
                       "fast_steps": 0, "native_steps": 0, "rtts_ms": [],
                       "hits": None, "mean_pixel_error_px": None,
                       "max_pixel_error_px": None}
            else:
                run = run_goal(args.cli_bin, endpoints["skycua_url"], arena_url,
                               goal, timeout=args.timeout)
            arena[label] = run
            all_rtts.extend(run.get("rtts_ms") or [])
            fast_steps += run.get("fast_steps", 0)
            native_steps += run.get("native_steps", 0)
            shot = capture_screenshot(artifacts, f"arena_{label.lower()}.png")
            if shot:
                screenshots.append(shot)
        # Mocks tasks: verify through harness/mocks_eval.py against the
        # local control port declared in mocks_tasks.json.
        try:
            with MOCKS_TASKS_PATH.open(encoding="utf-8") as fh:
                tasks_doc = json.load(fh)
            control_url = os.environ.get("HELLO_MOCKS_CONTROL_URL") or tasks_doc.get(
                "control_url", "http://127.0.0.1:8081")
            wanted = {t["id"]: t for t in tasks_doc.get("tasks", [])
                      if t.get("id") in LIVE_MOCK_TASK_IDS}
        except (OSError, ValueError) as exc:
            wanted, control_url = {}, "http://127.0.0.1:8081"
            print(f"WARNING: could not load mocks_tasks.json: {exc}", file=sys.stderr)
        for task_id in LIVE_MOCK_TASK_IDS:
            task = wanted.get(task_id)
            if task is None:
                mocks.append({"id": task_id, "ok": False, "failures": ["task not found"]})
                continue
            record = run_mock_task(args.cli_bin, endpoints["skycua_url"], task,
                                   control_url, timeout=args.timeout)
            mocks.append(record)
            run = record.get("run") or {}
            all_rtts.extend(run.get("rtts_ms") or [])
            fast_steps += run.get("fast_steps", 0)
            native_steps += run.get("native_steps", 0)
            shot = capture_screenshot(artifacts, f"mock_{task_id}.png")
            if shot:
                screenshots.append(shot)

    s1 = arena.get("S1", {})
    overall_ok = bool(skycua_probe["ok"] and minicpm_probe["ok"])
    if not args.probe_only:
        overall_ok = overall_ok and all(r.get("ok") for r in arena.values()) \
            and bool(mocks) and all(m.get("ok") for m in mocks)
    report = {
        "layer": 4,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "probe_only": bool(args.probe_only),
        "sandbox": os.environ.get("HELLO_SANDBOX") == "1",
        "endpoints": {
            "skycua_url": redact_url(endpoints["skycua_url"]) if endpoints["skycua_url"] else None,
            "minicpm_ws_url": redact_url(endpoints["minicpm_ws_url"]) if endpoints["minicpm_ws_url"] else None,
            "minicpm_ws_url_fallback": (redact_url(endpoints["minicpm_ws_url_fallback"])
                                        if endpoints["minicpm_ws_url_fallback"] else None),
            "source": endpoints["source"],
        },
        "skycua_probe": skycua_probe,
        "skycua": {"fast_steps": fast_steps, "native_steps": native_steps,
                   "rtts_ms": all_rtts, "latency": summarize_latencies(all_rtts)},
        "arena": arena,
        "arena_summary": {"hits": s1.get("hits"),
                          "mean_pixel_error_px": s1.get("mean_pixel_error_px"),
                          "max_pixel_error_px": s1.get("max_pixel_error_px")},
        "mocks": mocks,
        "minicpm": minicpm_probe,
        "screenshots": screenshots,
        "overall_ok": overall_ok,
    }
    report_path = write_report(artifacts / "live_report.json", report)
    print(f"report: {report_path} overall_ok={overall_ok} "
          f"fast={fast_steps} native={native_steps} "
          f"latency={report['skycua']['latency']}")
    return 0 if overall_ok else 1


# ---------------------------------------------------------------- tests --
# Self-tests: pure functions only, zero network / subprocess calls.

class TestRedactUrl(unittest.TestCase):
    def test_skycua_tailnet_collapses(self):
        self.assertEqual(redact_url("https://skycua.example123.ts.net"),
                         "<tailscale:skycua>")
        self.assertEqual(redact_url("https://skycua.example123.ts.net/readyz"),
                         "<tailscale:skycua>")

    def test_minicpm_tailnet_strips_query(self):
        url = ("wss://minicpm-o.example123.ts.net/v1/realtime"
               "?model=minicpm-o-5-5&mode=omni&api_key=sekret")
        self.assertEqual(redact_url(url), "<tailscale:minicpm-o>")
        self.assertNotIn("sekret", redact_url(url))

    def test_unknown_tailnet_label(self):
        self.assertEqual(redact_url("https://other.example123.ts.net/x"),
                         "<tailscale>")

    def test_public_fallback_keeps_model_mode_redacts_key(self):
        url = ("wss://llm-collective.e-gineering.com/v1/realtime"
               "?model=minicpm-o-5-5&mode=omni&api_key=sekret")
        out = redact_url(url)
        self.assertIn("model=minicpm-o-5-5", out)
        self.assertIn("mode=omni", out)
        self.assertIn("redacted", out)  # urlencoded <redacted> value
        self.assertNotIn("sekret", out)

    def test_userinfo_password_redacted(self):
        self.assertNotIn("hunter2", redact_url("https://user:hunter2@example.com/x"))
        self.assertIn("<redacted>", redact_url("https://user:hunter2@example.com/x"))

    def test_embedded_text_and_plain_url(self):
        text = "hit https://skycua.abc.ts.net/readyz then token=abc123 done"
        out = redact_text(text)
        self.assertIn("<tailscale:skycua>", out)
        self.assertNotIn("abc.ts.net", out)
        self.assertNotIn("abc123", out)
        self.assertEqual(redact_url("https://example.com/readyz"),
                         "https://example.com/readyz")


class TestPercentileAndLatency(unittest.TestCase):
    def test_percentiles_linear_interpolation(self):
        self.assertEqual(percentile([100, 200, 300, 400], 50), 250.0)
        self.assertEqual(percentile([100, 200, 300, 400], 95), 385.0)
        self.assertEqual(percentile([42], 95), 42.0)
        self.assertIsNone(percentile([], 50))

    def test_summarize_latencies(self):
        summary = summarize_latencies([100, 200, 300, 400])
        self.assertEqual(summary["count"], 4)
        self.assertEqual(summary["p50_ms"], 250.0)
        self.assertEqual(summary["p95_ms"], 385.0)
        self.assertEqual(summary["mean_ms"], 250.0)
        self.assertEqual(summary["max_ms"], 400.0)
        self.assertEqual(summarize_latencies([])["p50_ms"], None)


class TestResolveLiveEndpoints(unittest.TestCase):
    def test_env_vars_win_without_tailscale_call(self):
        calls = []
        resolved = resolve_live_endpoints(
            env={"SKYCUA_URL": "https://skycua.x.ts.net",
                 "MINICPM_WS_URL": "wss://minicpm-o.x.ts.net/v1/realtime"},
            runner=lambda cmd: calls.append(cmd) or None)
        self.assertEqual(resolved["source"], "env")
        self.assertEqual(calls, [])

    def test_magic_dns_suffix_construction(self):
        def runner(cmd):
            self.assertEqual(cmd, ["tailscale", "status", "--json"])
            return json.dumps({"MagicDNSSuffix": "tail1234.ts.net"})
        resolved = resolve_live_endpoints(env={}, runner=runner)
        self.assertEqual(resolved["skycua_url"], "https://skycua.tail1234.ts.net")
        self.assertEqual(
            resolved["minicpm_ws_url"],
            "wss://minicpm-o.tail1234.ts.net/v1/realtime?model=minicpm-o-5-5&mode=omni")
        self.assertEqual(resolved["source"], "tailscale_magic_dns")

    def test_llmc_fallback_only_with_api_key(self):
        resolved = resolve_live_endpoints(env={"LLMC_API_KEY": "k"},
                                          runner=lambda cmd: None)
        self.assertEqual(
            resolved["minicpm_ws_url"],
            "wss://llm-collective.e-gineering.com/v1/realtime"
            "?model=minicpm-o-5-5&mode=omni")
        self.assertIsNone(resolved["skycua_url"])
        unresolved = resolve_live_endpoints(env={}, runner=lambda cmd: None)
        self.assertIsNone(unresolved["minicpm_ws_url"])
        self.assertEqual(unresolved["source"], "unresolved")


class TestMetricExtraction(unittest.TestCase):
    def test_routes_rtts_and_arena_hits(self):
        payload = {
            "status": "ok", "terminal": "finished",
            "steps": [
                {"route": {"accepted": "fast"}, "timing_ms": {"server_total": 120.0}},
                {"route": {"accepted": "native"}, "timing_ms": {"server_total": 900.0}},
            ],
            "hits": [{"idx": 0, "errPx": 1.0}, {"idx": 1, "errPx": 3.0}],
        }
        metrics = extract_run_metrics(payload, json.dumps(payload))
        self.assertEqual((metrics["fast_steps"], metrics["native_steps"]), (1, 1))
        self.assertEqual(sorted(metrics["rtts_ms"]), [120.0, 900.0])
        self.assertEqual(metrics["hits"], 2)
        self.assertEqual(metrics["mean_pixel_error_px"], 2.0)
        self.assertEqual(metrics["max_pixel_error_px"], 3.0)

    def test_parse_cli_json_noisy_output(self):
        self.assertEqual(parse_cli_json('log line\n{"ready": true, "status": "ok"}\n'),
                         {"ready": True, "status": "ok"})
        self.assertIsNone(parse_cli_json("no json here"))


class TestReportSerialization(unittest.TestCase):
    def test_write_report_redacts_everything(self):
        import tempfile
        raw = {
            "endpoints": {"skycua_url": "https://skycua.secret123.ts.net"},
            "note": "see wss://minicpm-o.secret123.ts.net/v1/realtime?api_key=sekret",
            "nested": ["https://user:hunter2@example.com/?token=abc"],
        }
        with tempfile.TemporaryDirectory() as tmp:
            path = write_report(Path(tmp) / "sub" / "live_report.json", raw)
            text = path.read_text(encoding="utf-8")
        self.assertNotIn(".ts.net", text)
        self.assertNotIn("sekret", text)
        self.assertNotIn("hunter2", text)
        self.assertNotIn("abc", text)
        self.assertIn("<tailscale:skycua>", text)
        self.assertIn("<tailscale:minicpm-o>", text)
        self.assertEqual(json.loads(text)["endpoints"]["skycua_url"],
                         "<tailscale:skycua>")


if __name__ == "__main__":
    raise SystemExit(main())