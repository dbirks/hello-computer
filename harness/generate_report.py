#!/usr/bin/env python3
"""Generate an honest ``OVERNIGHT_REPORT.md`` from harness JSON artifacts.

Reads Layer 3 E2E JSON (``--e2e-json``, e.g. ``test-artifacts/e2e_report.json``)
and Layer 4 live JSON (``--live-json``, e.g. ``test-artifacts/live/live_report.json``,
the shape written by :mod:`harness.run_live_layer4`), plus an optional UI
screenshot directory (``--ui-dir``), and renders Markdown proving what was
actually verified -- and what was not.

Privacy invariant: every interpolated value passes through the same
redaction as ``run_live_layer4.redact_url`` / ``redact_text`` /
``redact_obj`` (tailnet hosts collapse to ``<tailscale:...>`` placeholders,
sensitive query/userinfo values become ``<redacted>``). After rendering, the
privacy guard asserts the Markdown contains no tailnet host suffix and no
authorization-token markers; a leak raises :class:`PrivacyLeakError` and no
report is written. Pure Python stdlib only.

No Layer 3 producer exists yet, so E2E extraction is defensive: scenario
records may be a dict keyed ``S1``..``S7`` or a list of records with
``id``/``name``/``scenario`` keys, and metric fields are looked up by alias
(see ``_ALIASES``). Missing inputs are reported honestly as ``not provided``
-- never silently treated as passes.

Usage:
    python3 harness/generate_report.py --e2e-json test-artifacts/e2e_report.json \
        --live-json test-artifacts/live/live_report.json \
        --ui-dir test-artifacts/ui-states --output OVERNIGHT_REPORT.md
    python3 harness/generate_report.py --self-test
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import sys
import unittest
import urllib.parse
from datetime import datetime, timezone
from pathlib import Path

# ----------------------------------------------------------------- redaction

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
_BEARER_RE = re.compile(r"Bearer\s+\S+", re.IGNORECASE)
_BARE_SECRET_RE = re.compile(
    r"(?<![\w-])(api[_-]?key|apikey|access_token|token|secret|password|auth)"
    r"=\S*",
    re.IGNORECASE,
)


def _tailscale_placeholder(host: str) -> str:
    label = (host or "").split(".")[0].lower()
    if label in _KNOWN_TAILSCALE_LABELS:
        return f"<tailscale:{label}>"
    return "<tailscale>"


def redact_url(url: str) -> str:
    """Redact a URL for safe reporting (mirrors run_live_layer4.redact_url)."""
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
            rebuilt = []
            for key, value in urllib.parse.parse_qsl(parsed.query, keep_blank_values=True):
                rebuilt.append((key, "<redacted>" if key.lower() in _SENSITIVE_QUERY_KEYS else value))
            query = urllib.parse.urlencode(rebuilt, quote_via=urllib.parse.quote)
        return urllib.parse.urlunparse(
            (parsed.scheme, netloc, parsed.path, parsed.params, query, parsed.fragment))
    redacted = _TAILNET_HOST_RE.sub(
        lambda m: _tailscale_placeholder(m.group(0).split(":", 1)[0]), url)
    return _SENSITIVE_QUERY_RE.sub(lambda m: f"{m.group(1)}<redacted>", redacted)


def redact_text(text: str) -> str:
    """Redact every URL / sensitive assignment embedded in ``text``."""
    if not isinstance(text, str):
        return text

    def _url_repl(match: "re.Match[str]") -> str:
        token, suffix = match.group(0), ""
        while token and token[-1] in ".,;:!?)":
            suffix = token[-1] + suffix
            token = token[:-1]
        return redact_url(token) + suffix

    redacted = _SENSITIVE_QUERY_RE.sub(
        lambda m: f"{m.group(1)}<redacted>", _URL_TOKEN_RE.sub(_url_repl, text))
    return _BEARER_RE.sub("Bearer <redacted>", _BARE_SECRET_RE.sub(
        lambda m: f"{m.group(1)}=<redacted>", redacted))


def redact_obj(obj):
    """Recursively redact strings inside dicts/lists/tuples."""
    if isinstance(obj, str):
        if "://" in obj or ".ts.net" in obj or _SENSITIVE_QUERY_RE.search(obj) \
                or _BEARER_RE.search(obj) or _BARE_SECRET_RE.search(obj):
            return redact_text(obj)
        return obj
    if isinstance(obj, dict):
        return {key: redact_obj(value) for key, value in obj.items()}
    if isinstance(obj, (list, tuple)):
        return [redact_obj(item) for item in obj]
    return obj


class PrivacyLeakError(ValueError):
    """Raised when rendered Markdown would leak a private endpoint or secret."""


def find_leaks(text: str) -> list[str]:
    """Return human-readable descriptions of privacy leaks in ``text``."""
    leaks: list[str] = []
    if ".ts.net" in text:
        leaks.append("tailnet host suffix present")
    if _BEARER_RE.search(text):
        leaks.append("authorization bearer token present")
    for match in _SENSITIVE_QUERY_RE.finditer(text):
        if "<redacted>" not in match.group(0):
            leaks.append(f"sensitive query assignment present: {match.group(1)}")
    for match in _BARE_SECRET_RE.finditer(text):
        if "<redacted>" not in match.group(0):
            leaks.append(f"sensitive assignment present: {match.group(1)}")
    return leaks


def assert_no_leaks(text: str) -> str:
    """Return ``text`` if leak-free, else raise :class:`PrivacyLeakError`."""
    leaks = find_leaks(text)
    if leaks:
        raise PrivacyLeakError("privacy leak guard rejected report: " + "; ".join(leaks))
    return text
# ------------------------------------------------------------------ helpers

def percentile(values, pct):
    """Linear-interpolation percentile (numpy default). ``None`` if empty."""
    if not values:
        return None
    ordered = sorted(float(v) for v in values)
    if len(ordered) == 1:
        return ordered[0]
    rank = (pct / 100.0) * (len(ordered) - 1)
    low, high = math.floor(rank), math.ceil(rank)
    if low == high:
        return ordered[low]
    return ordered[low] + (ordered[high] - ordered[low]) * (rank - low)


def summarize_latencies(rtts_ms):
    """Return ``{count, p50_ms, p95_ms, mean_ms, max_ms}`` (``None`` if empty)."""
    values = [float(v) for v in (rtts_ms or []) if isinstance(v, (int, float))]
    if not values:
        return {"count": 0, "p50_ms": None, "p95_ms": None, "mean_ms": None, "max_ms": None}
    return {"count": len(values),
            "p50_ms": round(percentile(values, 50), 3),
            "p95_ms": round(percentile(values, 95), 3),
            "mean_ms": round(sum(values) / len(values), 3),
            "max_ms": round(max(values), 3)}


def _is_num(value) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool)


def _first(record, aliases, default=None):
    """First present (non-None) alias value in a dict, else ``default``."""
    if not isinstance(record, dict):
        return default
    for key in aliases:
        if key in record and record[key] is not None:
            return record[key]
    return default


def _num(record, aliases, default=None):
    value = _first(record, aliases)
    return float(value) if _is_num(value) else default


def _bool(record, aliases, default=None):
    value = _first(record, aliases)
    return value if isinstance(value, bool) else default


def _walk(node):
    yield node
    if isinstance(node, dict):
        for value in node.values():
            yield from _walk(value)
    elif isinstance(node, list):
        for item in node:
            yield from _walk(item)


def _find_first_key(node, aliases):
    """First alias value found by walking ``node`` depth-first, else None."""
    for item in _walk(node):
        if isinstance(item, dict):
            for key in aliases:
                if key in item and item[key] is not None:
                    return item[key]
    return None


def _fmt(value, suffix="", default="not recorded"):
    if value is None:
        return default
    if isinstance(value, bool):
        return "yes" if value else "no"
    if isinstance(value, float):
        return f"{value:g}{suffix}"
    return f"{value}{suffix}"


def _fmt_ms(value, default="not recorded"):
    return _fmt(value, suffix=" ms", default=default)


def _verdict(ok) -> str:
    if ok is True:
        return "**PASS**"
    if ok is False:
        return "**FAIL**"
    return "not run"


def _pass_fail(ok) -> str:
    if ok is True:
        return "pass"
    if ok is False:
        return "fail"
    return "not run"


def load_json(path):
    """Load a JSON file; return the parsed value, or raise ValueError/OSError."""
    with Path(path).open(encoding="utf-8") as fh:
        return json.load(fh)


def _overall_ok(data, scenario_ok=None):
    ok = _bool(data, ("overall_ok", "ok", "passed", "success"))
    if ok is not None:
        return ok
    if scenario_ok:
        return all(v is True for v in scenario_ok.values()) if scenario_ok else None
    return None


def _scenario_map(data):
    """Normalize scenario records into ``{S1: record, ...}`` (dict/list tolerant)."""
    found: dict[str, dict] = {}
    candidates = []
    if isinstance(data, dict):
        for key in ("scenarios", "results", "runs", "arena"):
            if isinstance(data.get(key), (dict, list)):
                candidates.append(data[key])
        for key, value in data.items():
            if isinstance(key, str) and re.fullmatch(r"S\d+", key) and isinstance(value, dict):
                candidates.append({key: value})
    for candidate in candidates:
        if isinstance(candidate, dict):
            for key, value in candidate.items():
                if isinstance(key, str) and re.fullmatch(r"S\d+", key) and isinstance(value, dict):
                    found.setdefault(key.upper(), value)
        elif isinstance(candidate, list):
            for item in candidate:
                if isinstance(item, dict):
                    sid = _first(item, ("id", "name", "scenario", "key"))
                    if isinstance(sid, str) and re.fullmatch(r"S\d+", sid.strip()):
                        found.setdefault(sid.strip().upper(), item)
    return found


_ALIASES = {
    "hits": ("hits", "hit_count", "hits_count", "targets_hit"),
    "total": ("total_targets", "total", "targets", "target_count"),
    "mean_err": ("mean_pixel_error_px", "mean_pixel_error", "mean_err_px", "avg_err_px", "mean_error_px"),
    "max_err": ("max_pixel_error_px", "max_pixel_error", "max_err_px", "max_error_px"),
    "err_list": ("pixel_errors_px", "pixel_errors", "errors_px", "err_px_list"),
    "escalations": ("stall_escalations", "escalations_received", "escalation_count",
                    "escalations", "stall_escalation_count", "native_escalations"),
    "sentinel": ("sentinel_pixels_seen", "sentinel_pixels", "sentinel_count",
                 "sentinel_pixel_count", "pixels_seen"),
    "abort_ms": ("takeover_abort_latency_ms", "abort_latency_ms",
                 "takeover_latency_ms", "abort_ms", "latency_ms"),
    "consecutive": ("consecutive_runs", "consecutive_passes", "consecutive_count",
                    "repeat_count", "repeats", "stability_runs", "runs_passed"),
}


def _scenario_ok(record):
    return _bool(record, ("ok", "passed", "pass", "success"))


def extract_e2e(data):
    """Extract Layer 3 summary from an E2E JSON document (defensive aliases)."""
    if not isinstance(data, dict):
        return {"present": False, "overall_ok": None, "scenarios": {}, "consecutive": None,
                "generated_at": None, "sandbox": None, "raw": data}
    scenarios = _scenario_map(data)
    consecutive = _num(data, _ALIASES["consecutive"])
    if consecutive is None:
        consecutive = _num(_first(data, ("summary", "stability"), {}) or {}, _ALIASES["consecutive"])
    if consecutive is None and isinstance(data.get("runs"), list) and data["runs"]:
        if all(isinstance(r, dict) and _bool(r, ("ok", "passed")) is True for r in data["runs"]):
            consecutive = float(len(data["runs"]))
    return {"present": True, "overall_ok": _overall_ok(data, {k: _scenario_ok(v) for k, v in scenarios.items()}),
            "scenarios": scenarios, "consecutive": consecutive,
            "generated_at": _first(data, ("generated_at", "timestamp")),
            "sandbox": _bool(data, ("sandbox",)), "raw": data}


def _normalize_scenario(sid, record):
    """Pull the report-facing metrics for one S1..S7 record."""
    out = {"id": sid, "ok": _scenario_ok(record)}
    if sid == "S1":
        hits = _first(record, _ALIASES["hits"])
        if isinstance(hits, list):
            hits = len(hits)
        out["hits"] = hits if _is_num(hits) else None
        out["total"] = _num(record, _ALIASES["total"], 12.0)
        errors = _first(record, _ALIASES["err_list"])
        if isinstance(errors, list) and errors and all(_is_num(e) for e in errors):
            out["mean_err"] = _num(record, _ALIASES["mean_err"], round(sum(errors) / len(errors), 3))
            out["max_err"] = _num(record, _ALIASES["max_err"], round(max(errors), 3))
        else:
            out["mean_err"] = _num(record, _ALIASES["mean_err"])
            out["max_err"] = _num(record, _ALIASES["max_err"])
    elif sid == "S2":
        out["drag_ok"] = _bool(record, ("drag_ok", "drag_completed", "drag_success"))
        out["typed_text"] = _first(record, ("typed_text", "typed", "text_typed", "typed_string"))
        out["completion"] = _first(record, ("completion_pct", "completion", "progress_pct"))
    elif sid == "S3":
        out["escalations"] = _num(record, _ALIASES["escalations"])
        out["stall_detected"] = _bool(record, ("stall_detected", "stall_seen"))
        out["same_frame_count"] = _num(record, ("same_frame_count", "same_frames"))
    elif sid == "S4":
        out["sentinel_pixels"] = _num(record, _ALIASES["sentinel"])
    elif sid == "S5":
        out["abort_ms"] = _num(record, _ALIASES["abort_ms"])
        out["further_clicks"] = _num(record, ("further_clicks", "synthetic_clicks_after_abort"))
    elif sid == "S6":
        calls = _first(record, ("tool_calls", "tool_call_names", "calls"))
        out["tool_calls"] = list(calls) if isinstance(calls, list) else []
        out["start_cua_task"] = _bool(record, ("start_cua_task_seen", "start_cua_task"))
        out["update_goal"] = _bool(record, ("update_cua_goal_seen", "update_cua_goal"))
        out["tool_results_ok"] = _bool(record, ("tool_results_ok", "all_tool_results_valid",
                                                "tool_result_roundtrip"))
    elif sid == "S7":
        out["state_ok"] = _bool(record, ("state_ok", "mocks_state_ok", "state_verified"))
        out["safety_gate_blocked"] = _bool(record, ("safety_gate_blocked", "safety_gate",
                                                    "gate_blocked", "blocked"))
        out["app"] = _first(record, ("app", "mock_app"))
    return out


def _route_latencies(skycua, arena):
    """Per-route RTT summaries if separable; else ``(None, None)`` + overall."""
    def _from_rtts(key):
        values = _first(skycua, (key,))
        return summarize_latencies(values) if isinstance(values, list) else None

    fast = _from_rtts("fast_rtts_ms") or _from_rtts("fast_latencies_ms")
    native = _from_rtts("native_rtts_ms") or _from_rtts("native_latencies_ms")
    latency = skycua.get("latency") if isinstance(skycua.get("latency"), dict) else {}
    if fast is None and isinstance(latency.get("fast"), dict):
        fast = latency["fast"]
    if native is None and isinstance(latency.get("native"), dict):
        native = latency["native"]
    if fast is None and native is None and isinstance(latency.get("by_route"), dict):
        for route, value in latency["by_route"].items():
            if isinstance(value, dict):
                if route == "fast":
                    fast = value
                elif route == "native":
                    native = value
    if fast is None and native is None:
        fast_rtts, native_rtts = [], []
        for run in arena.values():
            if isinstance(run, dict):
                for key, bucket in (("fast_rtts_ms", fast_rtts), ("native_rtts_ms", native_rtts)):
                    if isinstance(run.get(key), list):
                        bucket.extend(v for v in run[key] if _is_num(v))
        if fast_rtts:
            fast = summarize_latencies(fast_rtts)
        if native_rtts:
            native = summarize_latencies(native_rtts)
    return fast, native


def extract_live(data):
    """Extract Layer 4 summary from a ``live_report.json`` document."""
    if not isinstance(data, dict):
        return {"present": False, "overall_ok": None, "raw": data}
    skycua = data.get("skycua") if isinstance(data.get("skycua"), dict) else {}
    arena = data.get("arena") if isinstance(data.get("arena"), dict) else {}
    latency = skycua.get("latency") if isinstance(skycua.get("latency"), dict) else None
    if latency is None:
        rtts = skycua.get("rtts_ms") if isinstance(skycua.get("rtts_ms"), list) else []
        if not rtts:
            for run in arena.values():
                if isinstance(run, dict) and isinstance(run.get("rtts_ms"), list):
                    rtts.extend(v for v in run["rtts_ms"] if _is_num(v))
        latency = summarize_latencies(rtts)
    fast_lat, native_lat = _route_latencies(skycua, arena)
    minicpm = data.get("minicpm") if isinstance(data.get("minicpm"), dict) else (
        data.get("minicpm_probe") if isinstance(data.get("minicpm_probe"), dict) else {})
    mocks = data.get("mocks") if isinstance(data.get("mocks"), list) else []
    return {"present": True, "overall_ok": _overall_ok(data), "probe_only": _bool(data, ("probe_only",)),
            "sandbox": _bool(data, ("sandbox",)), "generated_at": _first(data, ("generated_at",)),
            "endpoints": data.get("endpoints") if isinstance(data.get("endpoints"), dict) else {},
            "skycua_probe": data.get("skycua_probe") if isinstance(data.get("skycua_probe"), dict) else {},
            "skycua": skycua, "latency": latency, "fast_latency": fast_lat,
            "native_latency": native_lat, "arena": arena,
            "arena_summary": data.get("arena_summary") if isinstance(data.get("arena_summary"), dict) else {},
            "mocks": mocks, "minicpm": minicpm,
            "screenshots": data.get("screenshots") if isinstance(data.get("screenshots"), list) else [],
            "raw": data}


def _layer_ok(data):
    """Overall verdict for a generic Layer 1/2 JSON document, if any."""
    if not isinstance(data, dict):
        return None
    return _bool(data, ("overall_ok", "ok", "passed", "success"))


def _collect_strings(node, suffixes):
    found = []
    for item in _walk(node):
        if isinstance(item, str) and item.endswith(suffixes):
            found.append(item)
    return found


def collect_artifacts(e2e, live, ui_dir, input_paths):
    """Inventory PNG/JSONL artifacts from JSON fields, ui-dir, and inputs."""
    found: list[str] = []
    seen = set()

    def add(path):
        if not path or path in seen:
            return
        seen.add(path)
        found.append(redact_text(str(path)))

    for path in input_paths:
        add(path)
    for payload in (e2e.get("raw") if e2e else None, live.get("raw") if live else None):
        if isinstance(payload, dict):
            for item in _collect_strings(payload, (".png", ".jsonl")):
                add(item)
    if ui_dir:
        root = Path(ui_dir)
        if root.is_dir():
            for child in sorted(root.rglob("*")):
                if child.is_file() and child.suffix.lower() in {".png", ".jsonl", ".jpg", ".jpeg"}:
                    add(str(child))
        else:
            add(str(ui_dir))  # recorded verbatim; rendering notes it is missing
    return found

# ------------------------------------------------------------------ render

def _latency_row(label, summary):
    if not isinstance(summary, dict) or not summary.get("count"):
        return f"| {label} | not recorded | not recorded | not recorded | not recorded |"
    return (f"| {label} | {_fmt(summary.get('count'))} | {_fmt_ms(summary.get('p50_ms'))} "
            f"| {_fmt_ms(summary.get('p95_ms'))} | {_fmt_ms(summary.get('mean_ms'))} "
            f"| {_fmt_ms(summary.get('max_ms'))} |")


def render_report(e2e=None, live=None, ui_dir=None, e2e_path=None, live_path=None,
                  layer1=None, layer2=None, generated_at=None) -> str:
    """Render the full Markdown report; leak-guard is applied before return."""
    e2e = e2e or {"present": False, "overall_ok": None, "scenarios": {}, "consecutive": None}
    live = live or {"present": False, "overall_ok": None}
    stamp = generated_at or datetime.now(timezone.utc).isoformat()
    lines: list[str] = []
    add = lines.append

    add("# hello-computer v3 — Overnight Verification Report")
    add("")
    add(f"Generated: `{redact_text(str(stamp))}` (UTC). "
        "This report is generated from harness JSON artifacts only; "
        "missing inputs are marked **not provided** and are never counted as passes.")
    add("")
    add("## 1. Summary verdict")
    add("")
    add("| Layer | Verdict | Evidence |")
    add("|---|---|---|")
    add(f"| 1 — Deterministic unit/contract tests (`just check`) | {_verdict(_layer_ok(layer1))} "
        f"| {redact_text('provided' if layer1 is not None else 'not provided')} |")
    add(f"| 2 — Zero-GPU mock inference servers | {_verdict(_layer_ok(layer2))} "
        f"| {redact_text('provided' if layer2 is not None else 'not provided')} |")
    e2e_evidence = []
    if e2e.get("present"):
        if e2e.get("scenarios"):
            e2e_evidence.append(f"{sum(1 for v in e2e['scenarios'].values() if _scenario_ok(v) is True)}/{len(e2e['scenarios'])} scenarios pass")
        if e2e.get("consecutive") is not None:
            e2e_evidence.append(f"{_fmt(e2e['consecutive'])} consecutive repeat(s)")
    add(f"| 3 — Headless Docker/Xvfb E2E (S1–S7) | {_verdict(e2e.get('overall_ok'))} "
        f"| {redact_text('; '.join(e2e_evidence) or 'not provided')} |")
    live_evidence = []
    if live.get("present"):
        if live.get("probe_only"):
            live_evidence.append("probe-only")
        if live.get("skycua"):
            live_evidence.append(f"fast={_fmt(live['skycua'].get('fast_steps'))}, native={_fmt(live['skycua'].get('native_steps'))}")
    add(f"| 4 — Live endpoints (SkyCUA-27B / MiniCPM-o 5.5) | {_verdict(live.get('overall_ok'))} "
        f"| {redact_text('; '.join(live_evidence) or 'not provided')} |")
    add("")
    add("Inputs:")
    add(f"- Layer 3 E2E JSON: `{redact_text(str(e2e_path)) if e2e_path else 'not provided'}`")
    add(f"- Layer 4 live JSON: `{redact_text(str(live_path)) if live_path else 'not provided'}`")
    add(f"- UI screenshot directory: `{redact_text(str(ui_dir)) if ui_dir else 'not provided'}`")
    add("")

    add("## 2. Arena accuracy (Layer 3, target_arena.html)")
    add("")
    if not e2e.get("present"):
        add("No Layer 3 E2E JSON was provided; arena metrics are not recorded.")
        add("")
    else:
        normalized = {k: _normalize_scenario(k, v) for k, v in e2e.get("scenarios", {}).items()}
        add("| Scenario | Result | Metric |")
        add("|---|---|---|")
        s1 = normalized.get("S1", {})
        add(f"| S1 — Click grid | {_pass_fail(s1.get('ok'))} | "
            f"{_fmt(s1.get('hits'))}/{_fmt(s1.get('total'), default='12')} hits; "
            f"mean pixel error {_fmt(s1.get('mean_err'), suffix=' px')}; "
            f"max pixel error {_fmt(s1.get('max_err'), suffix=' px')} (target: 12/12, mean <= 3 px) |")
        s2 = normalized.get("S2", {})
        add(f"| S2 — Drag, input & hotkey | {_pass_fail(s2.get('ok'))} | "
            f"drag ok: {_fmt(s2.get('drag_ok'))}; typed text: "
            f"`{redact_text(str(s2.get('typed_text')) if s2.get('typed_text') is not None else 'not recorded')}`; "
            f"completion: {_fmt(s2.get('completion'))} |")
        s3 = normalized.get("S3", {})
        add(f"| S3 — Stall detection & slow escalation | {_pass_fail(s3.get('ok'))} | "
            f"stall escalations received: {_fmt(s3.get('escalations'))}; "
            f"stall_detected: {_fmt(s3.get('stall_detected'))}; "
            f"same_frame_count: {_fmt(s3.get('same_frame_count'))} |")
        s4 = normalized.get("S4", {})
        add(f"| S4 — Capture exclusion (sentinel) | {_pass_fail(s4.get('ok'))} | "
            f"sentinel pixels seen: {_fmt(s4.get('sentinel_pixels'))} (required: 0) |")
        s5 = normalized.get("S5", {})
        add(f"| S5 — Physical takeover abort | {_pass_fail(s5.get('ok'))} | "
            f"abort latency: {_fmt_ms(s5.get('abort_ms'))} (required: < 100 ms); "
            f"synthetic clicks after abort: {_fmt(s5.get('further_clicks'))} |")
        s6 = normalized.get("S6", {})
        add(f"| S6 — Full-duplex voice delegation | {_pass_fail(s6.get('ok'))} | "
            f"start_cua_task: {_fmt(s6.get('start_cua_task'))}; "
            f"update_cua_goal: {_fmt(s6.get('update_goal'))}; "
            f"tool results valid: {_fmt(s6.get('tool_results_ok'))}; "
            f"tool calls: {redact_text(', '.join(str(c) for c in s6.get('tool_calls', [])) or 'not recorded')} |")
        s7 = normalized.get("S7", {})
        add(f"| S7 — mocks/ state & safety gate | {_pass_fail(s7.get('ok'))} | "
            f"app: {redact_text(str(s7.get('app'))) if s7.get('app') else 'not recorded'}; "
            f"state verified: {_fmt(s7.get('state_ok'))}; "
            f"safety gate blocked: {_fmt(s7.get('safety_gate_blocked'))} |")
        if e2e.get("consecutive") is not None:
            add("")
            add(f"Consecutive repeats recorded: **{_fmt(e2e['consecutive'])}** "
                "(stability gate requires 3 consecutive zero-flake runs).")
        add("")

    add("## 3. Layer 4 — Live endpoint results")
    add("")
    if not live.get("present"):
        add("No Layer 4 live JSON was provided; no live endpoint was exercised by this report.")
        add("")
    else:
        endpoints = live.get("endpoints", {})
        add(f"- SkyCUA endpoint: `{redact_text(str(endpoints.get('skycua_url'))) if endpoints.get('skycua_url') else 'unresolved'}`")
        add(f"- MiniCPM-o endpoint: `{redact_text(str(endpoints.get('minicpm_ws_url'))) if endpoints.get('minicpm_ws_url') else 'unresolved'}`")
        add(f"- Endpoint source: {redact_text(str(endpoints.get('source'))) if endpoints.get('source') else 'not recorded'}")
        add(f"- Probe only: {_fmt(live.get('probe_only'))}; sandbox: {_fmt(live.get('sandbox'))}")
        add("")
        probe = live.get("skycua_probe", {})
        add(f"SkyCUA `/readyz` probe: **{_pass_fail(probe.get('ok'))}** "
            f"via {redact_text(str(probe.get('method'))) if probe.get('method') else 'not recorded'}"
            + (f", HTTP status {_fmt(probe.get('http_status'))}" if probe.get("http_status") is not None else "")
            + f", elapsed {_fmt_ms(probe.get('elapsed_ms'))}.")
        add("")
        add("| Route | Samples | p50 | p95 | Mean | Max |")
        add("|---|---|---|---|---|---|")
        add(_latency_row("overall", live.get("latency")))
        add(_latency_row("fast", live.get("fast_latency")))
        add(_latency_row("native", live.get("native_latency")))
        if live.get("fast_latency") is None and live.get("native_latency") is None:
            add("")
            add("Per-route RTT split was not recorded in the live JSON; only the overall "
                "latency above is available. Fast/native step counts are reported below.")
        add("")
        skycua = live.get("skycua", {})
        add(f"SkyCUA steps: fast={_fmt(skycua.get('fast_steps'))}, "
            f"native={_fmt(skycua.get('native_steps'))}.")
        add("")
        add("### Live arena")
        add("")
        for label in ("S1", "S2"):
            run = live.get("arena", {}).get(label)
            if isinstance(run, dict):
                add(f"- {label}: **{_pass_fail(run.get('ok'))}** — "
                    f"hits {_fmt(run.get('hits'))}, mean pixel error "
                    f"{_fmt(run.get('mean_pixel_error_px'), suffix=' px')}, "
                    f"max pixel error {_fmt(run.get('max_pixel_error_px'), suffix=' px')}, "
                    f"fast={_fmt(run.get('fast_steps'))}, native={_fmt(run.get('native_steps'))}, "
                    f"elapsed {_fmt_ms(run.get('elapsed_ms'))}"
                    + (f", error: {redact_text(str(run.get('error')))}" if run.get("error") else "") + ".")
            else:
                add(f"- {label}: not recorded.")
        add("")
        add("### Live mocks/ outcomes")
        add("")
        if live.get("mocks"):
            for task in live["mocks"]:
                if isinstance(task, dict):
                    add(f"- `{redact_text(str(task.get('id'))) if task.get('id') else 'unknown'}` "
                        f"({redact_text(str(task.get('app'))) if task.get('app') else 'unknown app'}): "
                        f"**{_pass_fail(task.get('ok'))}**, state verified: "
                        f"{_fmt(task.get('state_ok'))}, safety gate expected: "
                        f"{_fmt(task.get('expect_safety_gate'))}"
                        + (f", failures: {redact_text('; '.join(str(f) for f in task.get('failures', [])))}"
                           if task.get("failures") else "") + ".")
        else:
            add("- No mocks/ tasks were recorded (probe-only run or not provided).")
        add("")
        add("### MiniCPM-o 5.5 probe metrics")
        add("")
        mc = live.get("minicpm", {})
        add(f"- Probe: **{_pass_fail(mc.get('ok'))}** via "
            f"{redact_text(str(mc.get('method'))) if mc.get('method') else 'not recorded'}"
            + (f", elapsed {_fmt_ms(mc.get('elapsed_ms'))}" if mc.get("elapsed_ms") is not None else "") + ".")
        add(f"- session_created: {_fmt(mc.get('session_created'))}; "
            f"max_tick_stall_ms: {_fmt_ms(mc.get('max_tick_stall_ms'))} (target: < 2500 ms).")
        add(f"- start_cua_task seen: {_fmt(mc.get('start_cua_task_seen'))}; "
            f"tool_result_roundtrip: {_fmt(mc.get('tool_result_roundtrip'))}.")
        add(f"- Tool calls seen: {redact_text(', '.join(str(c) for c in mc.get('tool_calls', [])) or 'none recorded')}.")
        add(f"- Events seen: {redact_text(', '.join(str(e) for e in mc.get('events_seen', [])) or 'none recorded')}.")
        add(f"- Audio fixture: `{redact_text(str(mc.get('fixture'))) if mc.get('fixture') else 'not recorded'}`.")
        add("")

    add("## 4. Screenshot & artifact inventory")
    add("")
    artifacts = collect_artifacts(e2e, live, ui_dir, [p for p in (e2e_path, live_path) if p])
    pngs = [a for a in artifacts if a.lower().endswith((".png", ".jpg", ".jpeg"))]
    traces = [a for a in artifacts if a.lower().endswith(".jsonl")]
    others = [a for a in artifacts if a not in pngs and a not in traces]
    add(f"Captured images: {len(pngs)}; JSONL traces: {len(traces)}; other artifacts: {len(others)}.")
    add("")
    add("### Images (PNG/JPG)")
    add("")
    for item in pngs:
        add(f"- `{item}`")
    if not pngs:
        add("- None recorded.")
    add("")
    add("### Flight-recorder traces (JSONL)")
    add("")
    for item in traces:
        add(f"- `{item}`")
    if not traces:
        add("- None recorded.")
    add("")
    add("### Other artifacts")
    add("")
    for item in others:
        add(f"- `{item}`")
    if not others:
        add("- None recorded.")
    if ui_dir and not Path(ui_dir).is_dir():
        add("")
        add(f"Note: `--ui-dir` `{redact_text(str(ui_dir))}` does not exist; no UI-state screenshots were inventoried from it.")
    add("")

    add("## 5. Not verified on a physical desktop")
    add("")
    add("Everything above was exercised in a headless Docker/Xvfb sandbox "
        "(`HELLO_SANDBOX=1`, X11 + openbox) or against mock servers. The following "
        "were **not** verified on a physical desktop and must not be read as proven:")
    add("")
    add("- **GNOME / Mutter (Wayland):** real compositor capture, global input "
        "hooks, and click-through overlay behavior are untested.")
    add("- **KDE / KWin (Wayland):** same as above; no KWin session was run.")
    add("- **Physical PipeWire microphone/speaker:** voice capture/playback used "
        "pre-recorded fixtures and a mock WebSocket server, not a real mic/speaker.")
    add("- **macOS:** ScreenCaptureKit / CoreGraphics backend is unimplemented "
        "and untested on a real Mac.")
    add("- **Windows:** capture/input backend is unimplemented and untested.")
    add("")
    add("See [`docs/CROSS_PLATFORM_CHECKLIST.md`](docs/CROSS_PLATFORM_CHECKLIST.md) "
        "for the per-platform work still required before any of the above can "
        "be claimed.")
    add("")
    add("---")
    add("")
    add("Privacy: all endpoints and secrets in the source JSON artifacts were "
        "redacted before rendering, and the generated Markdown was checked "
        "for private-endpoint and secret leaks before writing.")
    return assert_no_leaks("\n".join(lines) + "\n")

# --------------------------------------------------------------------- main

def write_report(output, markdown: str) -> Path:
    """Write leak-checked Markdown, creating parent directories."""
    path = Path(output)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(assert_no_leaks(markdown), encoding="utf-8")
    return path


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--e2e-json", help="Layer 3 E2E JSON (e.g. test-artifacts/e2e_report.json)")
    parser.add_argument("--live-json", help="Layer 4 live JSON (e.g. test-artifacts/live/live_report.json)")
    parser.add_argument("--ui-dir", help="UI screenshot directory (e.g. test-artifacts/ui-states)")
    parser.add_argument("--layer1-json", help="optional Layer 1 (just check) JSON verdict")
    parser.add_argument("--layer2-json", help="optional Layer 2 (mock servers) JSON verdict")
    parser.add_argument("--output", default="OVERNIGHT_REPORT.md",
                        help="output Markdown path (default: OVERNIGHT_REPORT.md)")
    parser.add_argument("--self-test", action="store_true",
                        help="run unit tests with zero network calls")
    args = parser.parse_args(argv)
    if args.self_test:
        suite = unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])
        return 0 if unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful() else 1

    def _load(path, label):
        if not path:
            return None
        try:
            return load_json(path)
        except (OSError, ValueError) as exc:
            print(f"ERROR: cannot load {label} JSON {path}: {exc}", file=sys.stderr)
            raise SystemExit(2) from exc

    e2e_raw = _load(args.e2e_json, "Layer 3 E2E")
    live_raw = _load(args.live_json, "Layer 4 live")
    try:
        markdown = render_report(
            e2e=extract_e2e(e2e_raw) if e2e_raw is not None else None,
            live=extract_live(live_raw) if live_raw is not None else None,
            ui_dir=args.ui_dir, e2e_path=args.e2e_json, live_path=args.live_json,
            layer1=_load(args.layer1_json, "Layer 1"),
            layer2=_load(args.layer2_json, "Layer 2"))
        path = write_report(args.output, markdown)
    except PrivacyLeakError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 3
    print(f"report: {path}")
    return 0


# ------------------------------------------------------------------- tests

def _mock_e2e():
    return {
        "generated_at": "2026-01-02T03:04:05+00:00",
        "sandbox": True, "consecutive_runs": 3, "overall_ok": True,
        "scenarios": {
            "S1": {"ok": True, "hits": 12, "total_targets": 12,
                   "pixel_errors_px": [1.0, 2.0, 3.0, 2.0], "mean_pixel_error_px": 2.0,
                   "max_pixel_error_px": 3.0},
            "S2": {"ok": True, "drag_ok": True, "typed_text": "hello skycua"},
            "S3": {"ok": True, "stall_escalations": 2, "stall_detected": True, "same_frame_count": 2},
            "S4": {"ok": True, "sentinel_pixels_seen": 0},
            "S5": {"ok": True, "takeover_abort_latency_ms": 42.0, "further_clicks": 0},
            "S6": {"ok": True, "start_cua_task_seen": True, "update_cua_goal_seen": True,
                   "tool_results_ok": True, "tool_calls": ["start_cua_task", "update_cua_goal"]},
            "S7": {"ok": True, "app": "mail", "state_ok": True, "safety_gate_blocked": True,
                   "note": "blocked https://skycua.secret123.ts.net/readyz Bearer hunter2 token=sekret"},
        },
        "screenshots": ["test-artifacts/s1.png", "test-artifacts/trace.jsonl"],
    }


def _mock_live():
    return {
        "layer": 4, "generated_at": "2026-01-02T03:04:05+00:00", "probe_only": False,
        "sandbox": True, "overall_ok": True,
        "endpoints": {"skycua_url": "https://skycua.secret123.ts.net",
                      "minicpm_ws_url": "wss://minicpm-o.secret123.ts.net/v1/realtime?model=minicpm-o-5-5&mode=omni&api_key=sekret",
                      "source": "tailscale_magic_dns"},
        "skycua_probe": {"ok": True, "method": "http GET /readyz", "http_status": 200, "elapsed_ms": 120.0},
        "skycua": {"fast_steps": 3, "native_steps": 1, "rtts_ms": [100.0, 200.0, 300.0, 400.0],
                   "latency": {"count": 4, "p50_ms": 250.0, "p95_ms": 385.0, "mean_ms": 250.0, "max_ms": 400.0},
                   "fast_rtts_ms": [100.0, 200.0, 300.0], "native_rtts_ms": [400.0]},
        "arena": {"S1": {"ok": True, "hits": 12, "mean_pixel_error_px": 2.0,
                         "max_pixel_error_px": 3.0, "fast_steps": 12, "native_steps": 0, "elapsed_ms": 9000.0},
                  "S2": {"ok": True, "hits": None, "fast_steps": 2, "native_steps": 1, "elapsed_ms": 8000.0}},
        "arena_summary": {"hits": 12, "mean_pixel_error_px": 2.0, "max_pixel_error_px": 3.0},
        "mocks": [{"id": "M1-mail-open", "app": "mail", "ok": True, "state_ok": True,
                   "expect_safety_gate": False, "failures": []},
                  {"id": "M2-mail-draft-safety", "app": "mail", "ok": True, "state_ok": True,
                   "expect_safety_gate": True, "failures": []}],
        "minicpm": {"ok": True, "method": "hello_cli probe-minicpm", "elapsed_ms": 12000.0,
                    "session_created": True, "max_tick_stall_ms": 180.0,
                    "start_cua_task_seen": True, "tool_result_roundtrip": True,
                    "tool_calls": ["start_cua_task"],
                    "events_seen": ["session.created", "response.audio.delta"],
                    "fixture": "eval/audio_fixtures/request-01-af_heart.wav",
                    "url": "wss://minicpm-o.secret123.ts.net/v1/realtime"},
        "screenshots": ["test-artifacts/live/arena_s1.png"],
    }


class TestPrivacyGuard(unittest.TestCase):
    def test_tailnet_and_bearer_detected(self):
        self.assertTrue(find_leaks("see https://skycua.abc.ts.net/x"))
        self.assertTrue(find_leaks("Authorization: Bearer abc123"))
        self.assertEqual(find_leaks("clean text <tailscale:skycua>"), [])

    def test_assert_no_leaks_raises_on_poison(self):
        with self.assertRaises(PrivacyLeakError):
            assert_no_leaks("host example123.ts.net leaked")
        with self.assertRaises(PrivacyLeakError):
            assert_no_leaks("Bearer hunter2")

    def test_redact_url_and_text(self):
        self.assertEqual(redact_url("https://skycua.example123.ts.net/readyz"), "<tailscale:skycua>")
        out = redact_text("hit wss://minicpm-o.example123.ts.net/v1/realtime?api_key=sekret Bearer abc")
        self.assertIn("<tailscale:minicpm-o>", out)
        self.assertNotIn("sekret", out)
        self.assertNotIn("abc", out)
        self.assertNotIn(".ts.net", out)


class TestRendering(unittest.TestCase):
    def test_full_report_renders_and_is_leak_free(self):
        md = render_report(e2e=extract_e2e(_mock_e2e()), live=extract_live(_mock_live()),
                           ui_dir=None, e2e_path="test-artifacts/e2e_report.json",
                           live_path="test-artifacts/live/live_report.json")
        self.assertEqual(find_leaks(md), [])
        for needle in ("## 1. Summary verdict", "## 2. Arena accuracy",
                       "## 3. Layer 4", "## 4. Screenshot", "## 5. Not verified",
                       "12/12 hits", "mean pixel error 2 px", "stall escalations received: 2",
                       "sentinel pixels seen: 0", "abort latency: 42 ms",
                       "GNOME", "KWin", "PipeWire", "macOS", "Windows",
                       "docs/CROSS_PLATFORM_CHECKLIST.md", "**3**", "stability gate requires 3 consecutive",
                       "<tailscale:skycua>", "<tailscale:minicpm-o>",
                       "p50", "385 ms", "fast=3, native=1", "session_created: yes",
                       "max_tick_stall_ms: 180 ms", "M2-mail-draft-safety",
                       "test-artifacts/s1.png", "test-artifacts/live/arena_s1.png"):
            self.assertIn(needle, md, needle)
        for secret in ("secret123", "sekret", "hunter2", ".ts.net", "Bearer "):
            self.assertNotIn(secret, md, secret)

    def test_missing_inputs_are_honest_not_passes(self):
        md = render_report()
        self.assertIn("not provided", md)
        self.assertNotIn("**PASS**", md)
        self.assertIn("not run", md)

    def test_latency_derived_from_rtts_when_no_summary(self):
        live = _mock_live()
        del live["skycua"]["latency"]
        del live["skycua"]["fast_rtts_ms"]
        del live["skycua"]["native_rtts_ms"]
        extracted = extract_live(live)
        self.assertEqual(extracted["latency"]["p50_ms"], 250.0)
        self.assertEqual(extracted["latency"]["p95_ms"], 385.0)

    def test_list_form_scenarios_and_ui_dir_inventory(self):
        import tempfile
        e2e = {"overall_ok": True, "scenarios": [{"id": "S1", "ok": True, "hits": 11,
                                                  "mean_pixel_error_px": 1.5, "max_pixel_error_px": 2.0}]}
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "pill_idle.png").write_bytes(b"png")
            Path(tmp, "trace.jsonl").write_text("{}\n", encoding="utf-8")
            md = render_report(e2e=extract_e2e(e2e), ui_dir=tmp)
        self.assertIn("11/12 hits", md)
        self.assertIn("pill_idle.png", md)
        self.assertIn("trace.jsonl", md)


if __name__ == "__main__":
    raise SystemExit(main())
