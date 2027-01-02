#!/usr/bin/env python3
"""Zero-dependency mock MiniCPM-o 5.5 ``/v1/realtime`` server for E2E tests.

Pure-stdlib asyncio RFC 6455 WebSocket server (no third-party packages).
Supports both dialects from ``docs/PROTOCOL_NOTES.md``:

- ``openbmb_fc_duplex`` (detected from ``session.init``):
  tool calls via ``response.tool_call.begin`` / ``response.tool_call.done``,
  results via ``input.tool_result``.
- ``openai_compat`` (detected from ``session.update``):
  tool calls via ``response.function_call_arguments.done``,
  results via ``conversation.item.create`` ``function_call_output``.

A companion HTTP server exposes ``GET /debug/stats`` and ``POST /debug/reset``
so ``harness/run_e2e.py`` can assert on the session cleanly.
"""

from __future__ import annotations

import argparse
import asyncio
import base64
import hashlib
import json
import re
import struct
import time
import uuid

WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
REQUIRED_TOOLS = {
    "start_cua_task",
    "update_cua_goal",
    "pause_or_stop_cua",
    "get_cua_status",
}
MAX_TOOL_RESULT_CHARS = 3000
MAX_REPLY_MS = 250.0
_UNIT_RE = re.compile(r"unit_(\d+)")


def fresh_stats() -> dict:
    return {
        "connected": 0,
        "dialect": None,
        "units_received": 0,
        "tool_calls_sent": 0,
        "tool_results_received": 0,
        "invalid_tool_results": 0,
        "max_reply_ms": 0.0,
        "standalone_events_received": 0,
        "tools_valid": False,
        "tools_received": [],
    }


class MockState:
    """Shared session state (single asyncio loop, so no locking needed)."""

    def __init__(self) -> None:
        self.stats = fresh_stats()
        # call_id -> monotonic timestamp (seconds) when the call was sent
        self.pending: dict[str, float] = {}

    def reset(self) -> None:
        self.stats = fresh_stats()
        self.pending.clear()

    def snapshot(self) -> dict:
        snap = dict(self.stats)
        snap["tools_received"] = list(self.stats["tools_received"])
        return snap


# ---------------------------------------------------------------- WS framing

def ws_accept_key(key: str) -> str:
    digest = hashlib.sha1((key + WS_GUID).encode("ascii")).digest()
    return base64.b64encode(digest).decode("ascii")


def encode_frame(payload: bytes, opcode: int = 0x1) -> bytes:
    """Server -> client frame (unmasked)."""
    first = 0x80 | (opcode & 0x0F)
    length = len(payload)
    if length < 126:
        header = bytes([first, length])
    elif length < 65536:
        header = bytes([first, 126]) + struct.pack(">H", length)
    else:
        header = bytes([first, 127]) + struct.pack(">Q", length)
    return header + payload


async def read_exact(reader: asyncio.StreamReader, n: int) -> bytes:
    if n <= 0:
        return b""
    data = await reader.readexactly(n)
    return data


async def read_frame(reader: asyncio.StreamReader) -> tuple[bool, int, bytes] | None:
    """Read one client frame; return (fin, opcode, payload) or None on EOF."""
    try:
        header = await read_exact(reader, 2)
    except asyncio.IncompleteReadError:
        return None
    if len(header) < 2:
        return None
    first, second = header[0], header[1]
    fin = bool(first & 0x80)
    opcode = first & 0x0F
    length = second & 0x7F
    if length == 126:
        length = struct.unpack(">H", await read_exact(reader, 2))[0]
    elif length == 127:
        length = struct.unpack(">Q", await read_exact(reader, 8))[0]
    mask_key: bytes | None = None
    if second & 0x80:
        mask_key = await read_exact(reader, 4)
    payload = await read_exact(reader, length) if length else b""
    if mask_key is not None:
        payload = bytes(b ^ mask_key[i % 4] for i, b in enumerate(payload))
    return fin, opcode, payload


async def read_message(reader: asyncio.StreamReader,
                       writer: asyncio.StreamWriter) -> str | None:
    """Return one complete text message, handling fragments/ping/close."""
    parts: list[bytes] = []
    while True:
        frame = await read_frame(reader)
        if frame is None:
            return None
        fin, opcode, payload = frame
        if opcode == 0x9:  # ping -> pong
            writer.write(encode_frame(payload, opcode=0xA))
            await writer.drain()
            continue
        if opcode == 0xA:  # pong
            continue
        if opcode == 0x8:  # close
            return None
        if opcode in (0x1, 0x2, 0x0):
            parts.append(payload)
            if fin:
                return b"".join(parts).decode("utf-8", "replace")


async def send_json(writer: asyncio.StreamWriter, obj: dict) -> None:
    writer.write(encode_frame(json.dumps(obj).encode("utf-8"), opcode=0x1))
    await writer.drain()


# ------------------------------------------------------------- session logic

def extract_tool_names(init_msg: dict) -> list[str]:
    """Pull tool names from either dialect's init payload."""
    tools = []
    for container in (init_msg.get("payload"), init_msg.get("session")):
        if isinstance(container, dict) and isinstance(container.get("tools"), list):
            tools = container["tools"]
            break
    names: list[str] = []
    for tool in tools:
        if not isinstance(tool, dict):
            continue
        fn = tool.get("function") if isinstance(tool.get("function"), dict) else {}
        name = fn.get("name") or tool.get("name")
        if isinstance(name, str) and name:
            names.append(name)
    return names


def unit_index_of(msg: dict, fallback: int) -> int:
    inp = msg.get("input") if isinstance(msg.get("input"), dict) else {}
    raw = inp.get("input_id") or msg.get("input_id") or ""
    match = _UNIT_RE.search(str(raw))
    if match:
        return int(match.group(1))
    for key in ("unit_index", "unit"):
        if isinstance(inp.get(key), int):
            return inp[key]
        if isinstance(msg.get(key), int):
            return msg[key]
    return fallback


async def fire_tool_call(state: MockState, writer: asyncio.StreamWriter,
                         session_id: str, name: str, arguments: dict,
                         unit_index: int) -> None:
    call_id = f"{session_id}-fc-call-{state.stats['tool_calls_sent']}"
    state.pending[call_id] = time.monotonic()
    state.stats["tool_calls_sent"] += 1
    if state.stats["dialect"] == "openai_compat":
        await send_json(writer, {
            "type": "response.function_call_arguments.done",
            "call_id": call_id,
            "name": name,
            "arguments": json.dumps(arguments),
            "unit_index": unit_index,
        })
    else:  # openbmb_fc_duplex (default until dialect detected)
        await send_json(writer, {
            "type": "response.tool_call.begin",
            "tool_call_id": call_id,
            "unit_index": unit_index,
            "call": {"name": name},
        })
        await send_json(writer, {
            "type": "response.tool_call.done",
            "tool_call_id": call_id,
            "unit_index": unit_index,
            "call": {"name": name, "arguments": arguments},
        })


def validate_tool_result(state: MockState, call_id: object, output: object) -> None:
    """Validate one tool reply against the pending call; update stats."""
    sent_at = state.pending.pop(call_id, None) if isinstance(call_id, str) else None
    if not isinstance(call_id, str) or sent_at is None:
        state.stats["invalid_tool_results"] += 1
        return
    if not isinstance(output, str) or not output.strip() \
            or len(output) > MAX_TOOL_RESULT_CHARS:
        state.stats["invalid_tool_results"] += 1
        return
    latency_ms = (time.monotonic() - sent_at) * 1000.0
    state.stats["max_reply_ms"] = max(state.stats["max_reply_ms"], latency_ms)
    if latency_ms >= MAX_REPLY_MS:
        # Recorded, but the reply itself is well-formed; latency is a
        # separate quality signal checked by run_e2e via max_reply_ms.
        pass
    state.stats["tool_results_received"] += 1


async def handle_ws_connection(reader: asyncio.StreamReader,
                               writer: asyncio.StreamWriter,
                               state: MockState) -> None:
    try:
        request = b""
        while b"\r\n\r\n" not in request:
            chunk = await asyncio.wait_for(reader.read(4096), timeout=10)
            if not chunk:
                return
            request += chunk
        lines = request.decode("iso-8859-1", "replace").split("\r\n")
        if not lines or not lines[0].startswith("GET "):
            writer.close()
            return
        path = lines[0].split(" ")[1].split("?", 1)[0]
        headers = {}
        for line in lines[1:]:
            if ": " in line:
                k, v = line.split(": ", 1)
                headers[k.lower()] = v
        if path != "/v1/realtime" or headers.get("upgrade", "").lower() != "websocket" \
                or "sec-websocket-key" not in headers:
            writer.write(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
            await writer.drain()
            return
        writer.write((
            "HTTP/1.1 101 Switching Protocols\r\n"
            "Upgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Accept: {ws_accept_key(headers['sec-websocket-key'])}\r\n\r\n"
        ).encode("ascii"))
        await writer.drain()
    except (asyncio.TimeoutError, asyncio.IncompleteReadError, ConnectionError):
        return

    state.stats["connected"] += 1
    session_id = uuid.uuid4().hex
    unit_count = 0
    try:
        while True:
            raw = await read_message(reader, writer)
            if raw is None:
                break
            try:
                msg = json.loads(raw)
            except json.JSONDecodeError:
                continue
            if not isinstance(msg, dict):
                continue
            mtype = msg.get("type")
            if mtype == "session.init":
                state.stats["dialect"] = "openbmb_fc_duplex"
                names = extract_tool_names(msg)
                state.stats["tools_received"] = names
                state.stats["tools_valid"] = REQUIRED_TOOLS.issubset(set(names))
                await send_json(writer, {
                    "type": "session.created", "session_id": session_id,
                    "mode": "full_duplex", "input_mode": "omni",
                })
            elif mtype == "session.update":
                state.stats["dialect"] = "openai_compat"
                names = extract_tool_names(msg)
                state.stats["tools_received"] = names
                state.stats["tools_valid"] = REQUIRED_TOOLS.issubset(set(names))
                await send_json(writer, {
                    "type": "session.created", "session_id": session_id,
                    "mode": "full_duplex", "input_mode": "omni",
                })
            elif mtype == "input.append":
                idx = unit_index_of(msg, unit_count)
                unit_count += 1
                state.stats["units_received"] += 1
                if idx == 0:
                    await fire_tool_call(
                        state, writer, session_id, "start_cua_task",
                        {"goal": "arena_click_grid", "mode": "dual"}, idx)
                elif idx == 2:
                    await fire_tool_call(
                        state, writer, session_id, "update_cua_goal",
                        {"goal": "arena_click_grid_updated"}, idx)
                await send_json(writer, {
                    "type": "response.done", "unit_index": idx,
                    "text": "", "is_listen": True,
                })
            elif mtype == "input.tool_result":
                validate_tool_result(state, msg.get("tool_call_id"), msg.get("content"))
            elif mtype == "conversation.item.create":
                item = msg.get("item") if isinstance(msg.get("item"), dict) else {}
                if item.get("type") == "function_call_output":
                    validate_tool_result(state, item.get("call_id"), item.get("output"))
            elif mtype == "input.standalone_event":
                state.stats["standalone_events_received"] += 1
            elif mtype == "session.close":
                await send_json(writer, {"type": "session.closed"})
                break
            # All other client messages are accepted and ignored.
    except (ConnectionError, asyncio.IncompleteReadError):
        pass
    finally:
        state.stats["connected"] = max(0, state.stats["connected"] - 1)
        try:
            writer.write(encode_frame(b"", opcode=0x8))
            await writer.drain()
        except (ConnectionError, BrokenPipeError):
            pass
        writer.close()


# -------------------------------------------------------------- stats server

async def handle_stats(reader: asyncio.StreamReader,
                       writer: asyncio.StreamWriter, state: MockState) -> None:
    try:
        request = b""
        while b"\r\n\r\n" not in request:
            chunk = await asyncio.wait_for(reader.read(4096), timeout=10)
            if not chunk:
                return
            request += chunk
        lines = request.decode("iso-8859-1", "replace").split("\r\n")
        parts = lines[0].split(" ") if lines else []
        method, path = (parts[0], parts[1]) if len(parts) >= 2 else ("", "")
        if method == "GET" and path == "/debug/stats":
            body = json.dumps(state.snapshot()).encode("utf-8")
            writer.write(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
                         b"Content-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body)
        elif method == "POST" and path == "/debug/reset":
            state.reset()
            writer.write(b'HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n'
                         b'Content-Length: 12\r\n\r\n{"ok": true}')
        elif method == "GET" and path in ("/healthz", "/readyz"):
            writer.write(b'HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n'
                         b'Content-Length: 12\r\n\r\n{"ok": true}')
        else:
            writer.write(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
        await writer.drain()
    except (asyncio.TimeoutError, asyncio.IncompleteReadError, ConnectionError):
        pass
    finally:
        writer.close()


async def serve(state: MockState, host: str, port: int, stats_port: int) -> None:
    ws_server = await asyncio.start_server(
        lambda r, w: handle_ws_connection(r, w, state), host, port)
    stats_server = await asyncio.start_server(
        lambda r, w: handle_stats(r, w, state), host, stats_port)
    print(f"mock_minicpm_ws listening on ws://{host}:{port}/v1/realtime "
          f"(stats http://{host}:{stats_port}/debug/stats)", flush=True)
    async with ws_server, stats_server:
        await asyncio.gather(ws_server.serve_forever(), stats_server.serve_forever())


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=18001)
    parser.add_argument("--stats-port", type=int, default=18002)
    args = parser.parse_args()
    asyncio.run(serve(MockState(), args.host, args.port, args.stats_port))


if __name__ == "__main__":
    main()