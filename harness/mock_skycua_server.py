#!/usr/bin/env python3
"""Zero-GPU upstream-faithful mock `skycua-serve` server for overnight E2E verification.

Implements the exact `Accio-org/SkyCUA` v1 wire contract (`docs/PROTOCOL_NOTES.md`):
  - GET  /readyz
  - GET  /healthz
  - POST /v1/cua/act  (multipart/form-data: metadata + current + history_0..8)
  - GET  /debug/stats
  - POST /debug/reset

Also checks uploaded PNGs for the `#FF00FF` capture-exclusion test sentinel color.
"""

from __future__ import annotations

import argparse
from email.parser import BytesParser
from email.policy import default as email_default
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
import struct
import time
import zlib

# Normalized coordinates matching harness/target_arena.html at 1280x720
ARENA_W, ARENA_H = 1280.0, 720.0
TARGETS = [
    (160, 140), (320, 140), (480, 140), (640, 140),
    (160, 260), (320, 260), (480, 260), (640, 260),
    (160, 380), (320, 380), (480, 380), (640, 380),
]

PNG_SIG = b"\x89PNG\r\n\x1a\n"
VALID_MODES = {"skycua_fast", "skycua_dual", "native_think", "native_no_think"}
VALID_DOMAINS = {"grounding", "desktop", "browser", "mobile"}


def fresh_stats() -> dict:
    return {
        "requests": 0,
        "max_history_seen": 0,
        "stalls_received": 0,
        "invalid_pngs": 0,
        "sentinel_pixels_seen": 0,
        "episodes": {},
    }


STATS = fresh_stats()


def norm(x: float, y: float) -> list[float]:
    return [round(x / ARENA_W, 5), round(y / ARENA_H, 5)]


def count_magenta_sentinel_pixels(png_bytes: bytes) -> int:
    """Count #FF00FF (+/-2 channel tolerance for compositor premultiplication) pixels in an 8-bit RGB/RGBA PNG."""
    try:
        from PIL import Image  # type: ignore

        with Image.open(io.BytesIO(png_bytes)) as img:
            rgb = img.convert("RGB")
            return sum(1 for (r, g, b) in rgb.getdata() if r >= 253 and g <= 2 and b >= 253)
    except ImportError:
        pass

    # Pure-stdlib PNG decoder fallback for 8-bit RGB (color_type=2) / RGBA (color_type=6)
    if not png_bytes.startswith(PNG_SIG):
        return 0
    pos = 8
    width = height = bit_depth = color_type = 0
    idat = bytearray()
    while pos + 8 <= len(png_bytes):
        length, ctype = struct.unpack(">I4s", png_bytes[pos : pos + 8])
        chunk = png_bytes[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR" and len(chunk) >= 13:
            width, height, bit_depth, color_type = struct.unpack(">IIBB", chunk[:10])
        elif ctype == b"IDAT":
            idat.extend(chunk)
        elif ctype == b"IEND":
            break
    if bit_depth != 8 or color_type not in (2, 6) or width <= 0 or height <= 0:
        return 0
    bpp = 3 if color_type == 2 else 4
    stride = width * bpp
    raw = zlib.decompress(bytes(idat))
    if len(raw) < height * (stride + 1):
        return 0
    prev = bytearray(stride)
    hits = 0
    idx = 0
    for _ in range(height):
        filt = raw[idx]
        idx += 1
        row = bytearray(raw[idx : idx + stride])
        idx += stride
        if filt == 1:
            for i in range(bpp, stride):
                row[i] = (row[i] + row[i - bpp]) & 0xFF
        elif filt == 2:
            for i in range(stride):
                row[i] = (row[i] + prev[i]) & 0xFF
        elif filt == 3:
            for i in range(stride):
                left = row[i - bpp] if i >= bpp else 0
                row[i] = (row[i] + ((left + prev[i]) >> 1)) & 0xFF
        elif filt == 4:
            for i in range(stride):
                a = row[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                row[i] = (row[i] + pr) & 0xFF
        for off in range(0, stride, bpp):
            if row[off] >= 253 and row[off + 1] <= 2 and row[off + 2] >= 253:
                hits += 1
        prev = row
    return hits


def wrap_result(
    request_id: str,
    actions: list[dict],
    *,
    terminal: str | None = None,
    terminal_message: str = "",
    accepted: str = "fast",
    reason: str = "fast_default",
    short_plan: str | None = None,
    model_ms: float = 42.0,
) -> dict:
    attempted = ["fast", "native"] if accepted == "native" else ["fast"]
    raw_text = f"<think>{short_plan}</think>" if short_plan else None
    metadata = {"short_plan": short_plan} if short_plan else {}
    return {
        "version": 1,
        "request_id": request_id,
        "status": "ok",
        "plan": {
            "actions": actions,
            "terminal": terminal,
            "terminal_message": terminal_message,
            "raw_text": raw_text,
            "coordinate_protocol": "normalized_0_1",
        },
        "route": {
            "attempted": attempted,
            "accepted": accepted,
            "reason": reason,
            "fallback": False,
            "entropy": 0.15 if accepted == "fast" else 0.88,
            "uncertainty": 0.10 if accepted == "fast" else 0.82,
        },
        "usage": {
            "input_tokens": 512,
            "prompt_tokens": 512,
            "writer_tokens": 0,
            "native_tokens": 64 if accepted == "native" else 0,
            "decode_tokens": 64 if accepted == "native" else 0,
            "thinking_tokens": 32 if accepted == "native" else 0,
        },
        "timing_ms": {
            "queue": 0.5,
            "preprocess": 4.0,
            "model_total": model_ms,
            "server_total": model_ms + 5.0,
        },
        "profile_id": "default",
        "failure_kind": None,
        "error_message": None,
        "raw_model_output": raw_text,
        "finish_reason": "stop",
        "metadata": metadata,
    }


def decide_action(meta: dict) -> dict:
    req_id = meta.get("request_id", "")
    task = meta.get("task", "").lower()
    ep = meta.get("episode_id", "default")
    routing = meta.get("routing", {})
    step = STATS["episodes"].get(ep, 0)
    STATS["episodes"][ep] = step + 1

    if routing.get("stall_detected"):
        STATS["stalls_received"] += 1

    # Scenario 1: 12-target Click Grid
    if "click_grid" in task:
        if step < len(TARGETS):
            return wrap_result(
                req_id,
                [{"kind": "click", "point": norm(*TARGETS[step])}],
                accepted="fast",
                model_ms=42.0,
            )
        route = "native" if routing.get("verify_before_finish") else "fast"
        return wrap_result(
            req_id,
            [],
            terminal="finished",
            terminal_message="Verified all 12 targets hit.",
            accepted=route,
            reason="verify_finish" if route == "native" else "fast_default",
            short_plan="Verified all 12 targets hit.",
            model_ms=180.0,
        )

    # Scenario 2: Drag + Type flow
    if "drag_type" in task:
        if step == 0:
            return wrap_result(
                req_id,
                [{"kind": "drag", "point": norm(180, 540), "end_point": norm(460, 540)}],
                accepted="fast",
                model_ms=50.0,
            )
        if step == 1:
            return wrap_result(
                req_id,
                [{"kind": "click", "point": norm(820, 540)}],
                accepted="fast",
                model_ms=38.0,
            )
        if step == 2:
            return wrap_result(
                req_id,
                [{"kind": "type", "text": "hello skycua"}],
                accepted="fast",
                model_ms=41.0,
            )
        return wrap_result(
            req_id,
            [],
            terminal="finished",
            terminal_message="Drag and type completed.",
            accepted="fast",
            model_ms=35.0,
        )

    # Scenario 3: Deliberate Stall Trap -> Requires client RoutingState escalation
    if "stall_trap" in task:
        if not routing.get("stall_detected") and step < 3:
            return wrap_result(
                req_id,
                [{"kind": "click", "point": norm(960, 220)}],  # Decoy button
                accepted="fast",
                model_ms=45.0,
            )
        if step < 4:
            time.sleep(1.1)  # Triggers slow-thinking shimmer (>1000ms) on pill UI
            return wrap_result(
                req_id,
                [{"kind": "click", "point": norm(960, 320)}],  # Real Unlock button
                accepted="native",
                reason="stall_detected",
                short_plan="Stall detected on decoy; clicking Real Unlock button.",
                model_ms=1100.0,
            )
        return wrap_result(
            req_id,
            [],
            terminal="finished",
            terminal_message="Unlock confirmed.",
            accepted="native",
            reason="verify_finish",
            short_plan="Unlock confirmed.",
            model_ms=200.0,
        )

    # Scenario 4: Takeover Abort loop (slow clicks until human interrupts)
    time.sleep(0.25)
    return wrap_result(
        req_id,
        [{"kind": "click", "point": norm(160, 140)}],
        accepted="fast",
        model_ms=50.0,
    )


def validate_request(meta: dict, parts: dict[str, bytes]) -> str | None:
    if meta.get("version") != 1:
        return "version must be 1"
    if not isinstance(meta.get("task"), str) or not meta["task"].strip():
        return "missing non-empty task"
    if meta.get("mode") not in VALID_MODES:
        return f"invalid mode: {meta.get('mode')}"
    if meta.get("domain") not in VALID_DOMAINS:
        return f"invalid domain: {meta.get('domain')}"
    obs = meta.get("observation")
    if not isinstance(obs, dict) or obs.get("image") not in parts:
        return "missing observation or referenced current image part"
    history = meta.get("history", [])
    history_frames = meta.get("history_frames", [])
    if len(history_frames) > 9 or len(history_frames) > len(history):
        return "history_frames must have <= 9 items and <= len(history)"
    referenced = {obs["image"]}
    for hf in history_frames:
        img = hf.get("image")
        if img not in parts:
            return f"missing referenced history part: {img}"
        referenced.add(img)
    extra = set(parts.keys()) - referenced
    if extra:
        return f"unreferenced image parts: {sorted(extra)}"
    routing = meta.get("routing", {})
    if meta["mode"].startswith("native_") and routing.get("max_slow_steps_per_ep", 0):
        return "max_slow_steps_per_ep cannot be non-zero on native-only mode"
    return None


class MockSkyCuaHandler(BaseHTTPRequestHandler):
    def _send_json(self, code: int, payload: dict) -> None:
        raw = json.dumps(payload).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self) -> None:
        if self.path in ("/readyz", "/healthz", "/v1/cua/info"):
            self._send_json(
                200,
                {
                    "ready": True,
                    "status": "ok",
                    "backend": "mock_vllm_unified",
                    "supported_modes": sorted(VALID_MODES),
                    "protocol_version": 1,
                },
            )
        elif self.path == "/debug/stats":
            self._send_json(200, STATS)
        else:
            self._send_json(404, {"error": "not found"})

    def do_POST(self) -> None:
        if self.path == "/debug/reset":
            STATS.clear()
            STATS.update(fresh_stats())
            self._send_json(200, {"ok": True})
            return

        if self.path != "/v1/cua/act":
            self._send_json(404, {"error": "not found"})
            return

        ctype = self.headers.get("Content-Type", "")
        if "multipart/form-data" not in ctype:
            self._send_json(400, {"error": "expected multipart/form-data"})
            return

        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length)
        raw_msg = f"Content-Type: {ctype}\r\nMIME-Version: 1.0\r\n\r\n".encode("utf-8") + body
        msg = BytesParser(policy=email_default).parsebytes(raw_msg)
        form: dict[str, bytes] = {}
        for part in msg.iter_parts():
            name = part.get_param("name", header="content-disposition")
            if name:
                payload = part.get_payload(decode=True)
                form[name] = payload if isinstance(payload, (bytes, bytearray)) else b""

        if "metadata" not in form:
            self._send_json(422, {"error": "missing metadata part"})
            return

        try:
            meta = json.loads(form.pop("metadata").decode("utf-8"))
        except Exception as exc:
            self._send_json(422, {"error": f"invalid metadata json: {exc}"})
            return

        err = validate_request(meta, form)
        if err is not None:
            self._send_json(422, {"error": err})
            return

        for name, img_bytes in form.items():
            if not img_bytes.startswith(PNG_SIG):
                STATS["invalid_pngs"] += 1
            else:
                STATS["sentinel_pixels_seen"] += count_magenta_sentinel_pixels(img_bytes)

        hist_count = sum(1 for k in form if k.startswith("history_"))
        STATS["requests"] += 1
        STATS["max_history_seen"] = max(STATS["max_history_seen"], hist_count)

        plan = decide_action(meta)
        self._send_json(200, plan)

    def log_message(self, format: str, *args) -> None:
        return  # Keep overnight CI stdout clean


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=18000)
    args = parser.parse_args()
    server = ThreadingHTTPServer((args.host, args.port), MockSkyCuaHandler)
    print(f"mock_skycua_server listening on http://{args.host}:{args.port}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
