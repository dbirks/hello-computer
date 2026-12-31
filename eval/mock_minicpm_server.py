#!/usr/bin/env python3
"""Strict, dependency-free OpenBMB fc_duplex WebSocket test server.

The server intentionally implements only the wire surface needed by the eval
harness.  It validates client frames instead of merely recording them, and a
JSON script drives reactive tool calls.  Script shape::

    {
      "steps": [{"name": "read_screen", "arguments": {"scope": "elements"}}],
      "reply": "Done",
      "trigger_abort_after_ms": 100
    }

A step may also use ``tool``/``args`` aliases and an ``expect`` object, which
is a subset match against the parsed ``input.tool_result`` content.  Abort
mode requires ``--control-socket``; the timer sends the same local abort
command as the production kill-switch control socket.
"""

from __future__ import annotations

import argparse
import asyncio
import base64
import binascii
import hashlib
import json
import os
import struct
import sys
import time
from pathlib import Path
from typing import Any
from urllib.parse import urlsplit

TOOL_NAMES = ["act", "hotkey", "focus_window", "read_screen", "stop_actions"]
MAX_MESSAGE_BYTES = 32 * 1024 * 1024
GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


class ProtocolFailure(Exception):
    """A wire or script violation, with an optional WebSocket close code."""

    def __init__(self, message: str, close_code: int = 1002) -> None:
        super().__init__(message)
        self.close_code = close_code


class WebSocket:
    """Small RFC 6455 server-side framing implementation."""

    def __init__(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        self.reader = reader
        self.writer = writer
        self.write_lock = asyncio.Lock()

    async def send_frame(self, opcode: int, payload: bytes = b"") -> None:
        length = len(payload)
        header = bytearray([0x80 | opcode])
        if length < 126:
            header.append(length)
        elif length <= 0xFFFF:
            header.append(126)
            header.extend(struct.pack("!H", length))
        else:
            header.append(127)
            header.extend(struct.pack("!Q", length))
        async with self.write_lock:
            self.writer.write(bytes(header) + payload)
            await self.writer.drain()

    async def send_json(self, value: dict[str, Any]) -> None:
        await self.send_frame(1, json.dumps(value, separators=(",", ":")).encode("utf-8"))

    async def close(self, code: int = 1000, reason: str = "") -> None:
        payload = struct.pack("!H", code) + reason.encode("utf-8")[:123]
        try:
            await self.send_frame(8, payload)
        except (ConnectionError, asyncio.IncompleteReadError, BrokenPipeError):
            pass

    async def _read_frame(self) -> tuple[bool, int, bytes]:
        try:
            first, second = await self.reader.readexactly(2)
        except asyncio.IncompleteReadError as exc:
            raise EOFError from exc
        fin = bool(first & 0x80)
        if first & 0x70:
            raise ProtocolFailure("RSV bits must be zero")
        opcode = first & 0x0F
        masked = bool(second & 0x80)
        length = second & 0x7F
        if not masked:
            raise ProtocolFailure("client frames must be masked")
        if opcode >= 8 and (not fin or length > 125):
            raise ProtocolFailure("invalid control frame")
        if length == 126:
            length = struct.unpack("!H", await self.reader.readexactly(2))[0]
        elif length == 127:
            raw_length = await self.reader.readexactly(8)
            if raw_length[0] & 0x80:
                raise ProtocolFailure("invalid 64-bit frame length")
            length = struct.unpack("!Q", raw_length)[0]
        if length > MAX_MESSAGE_BYTES:
            raise ProtocolFailure("frame too large", 1009)
        mask = await self.reader.readexactly(4)
        payload = await self.reader.readexactly(length)
        payload = bytes(value ^ mask[index % 4] for index, value in enumerate(payload))
        return fin, opcode, payload

    async def receive_message(self) -> tuple[int, bytes] | None:
        """Return a complete data message, transparently handling control frames."""
        fragmented_opcode: int | None = None
        fragments: list[bytes] = []
        while True:
            try:
                fin, opcode, payload = await self._read_frame()
            except asyncio.IncompleteReadError as exc:
                raise EOFError from exc
            if opcode == 8:
                await self.close(1000)
                return None
            if opcode == 9:
                await self.send_frame(10, payload)
                continue
            if opcode == 10:
                continue
            if opcode == 0:
                if fragmented_opcode is None:
                    raise ProtocolFailure("unexpected continuation frame")
                fragments.append(payload)
                if sum(map(len, fragments)) > MAX_MESSAGE_BYTES:
                    raise ProtocolFailure("message too large", 1009)
                if fin:
                    complete = b"".join(fragments)
                    return fragmented_opcode, complete
                continue
            if opcode not in (1, 2):
                raise ProtocolFailure("unsupported opcode")
            if fragmented_opcode is not None:
                raise ProtocolFailure("nested fragmented message")
            if fin:
                return opcode, payload
            fragmented_opcode = opcode
            fragments = [payload]


async def read_handshake(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> WebSocket:
    try:
        raw = await reader.readuntil(b"\r\n\r\n")
    except (asyncio.IncompleteReadError, asyncio.LimitOverrunError) as exc:
        raise ProtocolFailure("incomplete HTTP handshake") from exc
    if len(raw) > 16384:
        raise ProtocolFailure("HTTP handshake too large")
    try:
        lines = raw.decode("ascii").split("\r\n")
        method, target, version = lines[0].split(" ", 2)
    except (UnicodeDecodeError, ValueError) as exc:
        raise ProtocolFailure("malformed HTTP request line") from exc
    headers: dict[str, str] = {}
    for line in lines[1:]:
        if not line:
            continue
        if ":" not in line:
            raise ProtocolFailure("malformed HTTP header")
        key, value = line.split(":", 1)
        headers[key.strip().lower()] = value.strip()
    if method != "GET" or version != "HTTP/1.1":
        raise ProtocolFailure("WebSocket handshake must be HTTP/1.1 GET")
    if urlsplit(target).path != "/v1/realtime":
        raise ProtocolFailure("only /v1/realtime is accepted")
    if headers.get("upgrade", "").lower() != "websocket":
        raise ProtocolFailure("missing websocket Upgrade header")
    connection_tokens = {
        token.strip().casefold() for token in headers.get("connection", "").split(",")
    }
    if "upgrade" not in connection_tokens:
        raise ProtocolFailure("missing Connection Upgrade header")
    if headers.get("sec-websocket-version") != "13":
        raise ProtocolFailure("unsupported WebSocket version")
    key = headers.get("sec-websocket-key", "")
    try:
        decoded_key = base64.b64decode(key, validate=True)
    except (binascii.Error, ValueError) as exc:
        raise ProtocolFailure("invalid Sec-WebSocket-Key") from exc
    if len(decoded_key) != 16:
        raise ProtocolFailure("invalid Sec-WebSocket-Key length")
    accept = base64.b64encode(hashlib.sha1((key + GUID).encode("ascii")).digest()).decode("ascii")
    response = (
        "HTTP/1.1 101 Switching Protocols\r\n"
        "Upgrade: websocket\r\n"
        "Connection: Upgrade\r\n"
        f"Sec-WebSocket-Accept: {accept}\r\n\r\n"
    )
    writer.write(response.encode("ascii"))
    await writer.drain()
    return WebSocket(reader, writer)


def load_script(path: Path) -> dict[str, Any]:
    with path.open(encoding="utf-8") as handle:
        value = json.load(handle)
    if isinstance(value, list):
        value = {"steps": value}
    if not isinstance(value, dict) or not isinstance(value.get("steps", []), list):
        raise ValueError("script must be an object with a steps list")
    value.setdefault("steps", [])
    if "reply" not in value:
        value["reply"] = value.get("final_reply", value.get("text", "Done"))
    if not isinstance(value["reply"], str):
        raise ValueError("script reply must be a string")
    for index, step in enumerate(value["steps"]):
        if not isinstance(step, dict):
            raise ValueError(f"script step {index} must be an object")
        name = step.get("name", step.get("tool"))
        if name not in TOOL_NAMES:
            raise ValueError(f"script step {index} has an unknown tool")
        arguments = step.get("arguments", step.get("args", {}))
        if not isinstance(arguments, dict):
            raise ValueError(f"script step {index} arguments must be an object")
        step["name"] = name
        step["arguments"] = arguments
        if "expect" not in step and "expected_result" in step:
            step["expect"] = step["expected_result"]
        if "expect" in step and not isinstance(step["expect"], dict):
            raise ValueError(f"script step {index} expect must be an object")
    if "trigger_abort_after_ms" not in value and "abort_after_ms" in value:
        value["trigger_abort_after_ms"] = value["abort_after_ms"]
    delay = value.get("trigger_abort_after_ms")
    if delay is not None and (isinstance(delay, bool) or not isinstance(delay, (int, float)) or delay < 0):
        raise ValueError("trigger_abort_after_ms must be a non-negative number")
    if delay is not None and not value["steps"]:
        raise ValueError("abort mode requires at least one tool step")
    return value


def initial_report() -> dict[str, Any]:
    return {
        "protocol_valid": True,
        "listening": False,
        "ticks_received": 0,
        "tick_gaps_ms": [],
        "max_tick_gap_ms": 0.0,
        "tool_results": [],
        "replies": [],
        "standalone_events": [],
        "script_complete": False,
        "abort_triggered": False,
        "abort_verified": False,
        "errors": [],
    }


def write_report(path: Path, report: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + f".tmp.{os.getpid()}")
    with temporary.open("w", encoding="utf-8") as handle:
        json.dump(report, handle, indent=2, sort_keys=True)
        handle.write("\n")
        handle.flush()
        os.fsync(handle.fileno())
    os.replace(temporary, path)


def strict_base64(value: Any, description: str, *, allow_empty: bool = False) -> bytes:
    if not isinstance(value, str) or not value:
        raise ProtocolFailure(f"{description} must be non-empty base64", 1007)
    try:
        decoded = base64.b64decode(value, validate=True)
    except (binascii.Error, ValueError) as exc:
        raise ProtocolFailure(f"{description} is not valid base64", 1007) from exc
    if not decoded and not allow_empty:
        raise ProtocolFailure(f"{description} decoded to an empty value", 1007)
    return decoded


def parse_result_content(content: Any) -> dict[str, Any]:
    """Extract and parse the real JSON payload, never just its display text."""
    value = content
    if isinstance(value, dict) and "content" in value:
        value = value["content"]
    if isinstance(value, str):
        try:
            value = json.loads(value)
        except json.JSONDecodeError as exc:
            raise ProtocolFailure("tool result content is not JSON", 1007) from exc
    if not isinstance(value, dict):
        raise ProtocolFailure("tool result payload must be a JSON object", 1007)
    return value


def subset_matches(actual: dict[str, Any], expected: dict[str, Any]) -> bool:
    return all(actual.get(key) == value for key, value in expected.items())


class MockSession:
    def __init__(
        self,
        websocket: WebSocket,
        script: dict[str, Any],
        report: dict[str, Any],
        report_path: Path,
        control_socket: Path | None,
    ) -> None:
        self.ws = websocket
        self.script = script
        self.report = report
        self.report_path = report_path
        self.control_socket = control_socket
        self.initialized = False
        self.next_input = 0
        self.last_tick: float | None = None
        self.step_index = 0
        self.current_call: dict[str, Any] | None = None
        self.abort_call_id: str | None = None
        self.issued_call_ids: set[str] = set()
        self.abort_task: asyncio.Task[None] | None = None
        self.closed = False

    def save(self) -> None:
        write_report(self.report_path, self.report)

    def fail(self, message: str, close_code: int = 1002) -> None:
        self.report["protocol_valid"] = False
        self.report["errors"].append(message)
        self.save()
        raise ProtocolFailure(message, close_code)

    async def send(self, value: dict[str, Any]) -> None:
        await self.ws.send_json(value)

    async def handle_init(self, message: dict[str, Any]) -> None:
        if self.initialized:
            self.fail("duplicate session.init")
        payload = message.get("payload")
        if not isinstance(payload, dict) or payload.get("fc_duplex") is not True:
            self.fail("session.init requires payload.fc_duplex == true")
        tools = payload.get("tools")
        if not isinstance(tools, list) or len(tools) != len(TOOL_NAMES):
            self.fail("session.init must register exactly five tools")
        names: list[str] = []
        for tool in tools:
            if not isinstance(tool, dict) or tool.get("type") != "function":
                self.fail("each tool must be a function tool")
            function = tool.get("function")
            if not isinstance(function, dict) or not isinstance(function.get("name"), str):
                self.fail("each tool must have function.name")
            names.append(function["name"])
        if len(set(names)) != len(TOOL_NAMES) or set(names) != set(TOOL_NAMES):
            self.fail("session.init tool names do not match the five-tool contract")
        self.initialized = True
        await self.send({"type": "session.ready", "session_id": "mock-eval"})
        self.save()

    async def handle_append(self, message: dict[str, Any]) -> None:
        if not self.initialized:
            self.fail("input.append arrived before session.init")
        input_value = message.get("input")
        if not isinstance(input_value, dict):
            self.fail("input.append requires an input object")
        expected_id = f"unit_{self.next_input:06d}"
        if input_value.get("input_id") != expected_id:
            self.fail(f"input_id must be {expected_id}")
        audio = input_value.get("audio")
        if audio is None:
            audio = input_value.get("audio_base64")
        strict_base64(audio, "audio")
        frames = input_value.get("video_frames")
        if not isinstance(frames, list):
            self.fail("video_frames must be a list")
        for frame in frames:
            strict_base64(frame, "video frame")
        now = time.monotonic()
        if self.last_tick is not None:
            gap = (now - self.last_tick) * 1000.0
            self.report["tick_gaps_ms"].append(round(gap, 3))
            self.report["max_tick_gap_ms"] = max(self.report["max_tick_gap_ms"], round(gap, 3))
        self.last_tick = now
        self.next_input += 1
        self.report["ticks_received"] += 1
        self.save()
        if self.step_index == 0 and self.current_call is None and not self.report["script_complete"]:
            await self.send({"type": "response.unit.started", "input_id": expected_id})
            await self.emit_next_step(expected_id)

    async def emit_next_step(self, input_id: str) -> None:
        steps = self.script["steps"]
        if self.step_index >= len(steps):
            await self.finish_reply(input_id)
            return
        step = steps[self.step_index]
        self.step_index += 1
        call_id = str(step.get("tool_call_id") or f"call_{self.step_index:06d}")
        if call_id in self.issued_call_ids:
            self.fail("duplicate tool_call_id")
        self.issued_call_ids.add(call_id)
        self.current_call = {"id": call_id, "name": step["name"], "expect": step.get("expect")}
        if self.abort_call_id is None:
            self.abort_call_id = call_id
        await self.send({
            "type": "response.tool_call.done",
            "tool_call_id": call_id,
            "name": step["name"],
            "arguments": step["arguments"],
        })
        if self.script.get("trigger_abort_after_ms") is not None and self.abort_task is None:
            self.abort_task = asyncio.create_task(self.trigger_abort())
        self.save()

    async def finish_reply(self, input_id: str) -> None:
        if self.report["script_complete"]:
            return
        reply = self.script["reply"]
        self.report["replies"].append(reply)
        await self.send({"type": "response.spoken.delta", "delta": reply})
        await self.send({"type": "response.spoken.end"})
        await self.send({"type": "response.unit.committed", "input_id": input_id})
        self.report["script_complete"] = True
        self.current_call = None
        self.save()
        if self.script.get("trigger_abort_after_ms") is None:
            # Allow one more 1 s input.append tick so tick pacing is measured, then close cleanly.
            async def close_after_tick() -> None:
                await asyncio.sleep(1.3)
                try:
                    await self.ws.close(1000, "script_complete")
                except OSError:
                    pass
            asyncio.create_task(close_after_tick())

    async def trigger_abort(self) -> None:
        try:
            delay = float(self.script["trigger_abort_after_ms"]) / 1000.0
            await asyncio.sleep(delay)
            if self.control_socket is None:
                self.fail("abort mode requires --control-socket")
            _reader, writer = await asyncio.open_unix_connection(str(self.control_socket))
            writer.write(b'{"cmd":"abort"}\n')
            await writer.drain()
            self.report["abort_triggered"] = True
            self.save()
            writer.close()
            await writer.wait_closed()
        except asyncio.CancelledError:
            raise
        except (OSError, ProtocolFailure) as exc:
            self.report["protocol_valid"] = False
            self.report["errors"].append(f"abort trigger failed: {type(exc).__name__}")
            self.save()

    async def handle_tool_result(self, message: dict[str, Any]) -> None:
        call_id = message.get("tool_call_id")
        if not isinstance(call_id, str) or self.current_call is None or call_id != self.current_call["id"]:
            self.fail("tool result does not match the open tool_call_id")
        payload = parse_result_content(message.get("content"))
        expected = self.current_call.get("expect")
        if expected is not None and not subset_matches(payload, expected):
            self.fail("tool result did not satisfy the script expectation")
        self.report["tool_results"].append({
            "tool_call_id": call_id,
            "name": self.current_call["name"],
            "payload": payload,
        })
        self.current_call = None
        self.save()
        if payload.get("aborted") is True:
            return
        if self.script.get("trigger_abort_after_ms") is not None and self.abort_call_id == call_id:
            # Keep the abort script open until the local kill switch settles it.
            return
        await self.emit_next_step(self.last_input_id())

    def last_input_id(self) -> str:
        return f"unit_{max(0, self.next_input - 1):06d}"

    async def handle_standalone(self, message: dict[str, Any]) -> None:
        event_type = message.get("event_type")
        content = message.get("content")
        if not isinstance(event_type, str) or not event_type or not isinstance(content, str):
            self.fail("standalone_event requires event_type and string content")
        self.report["standalone_events"].append({"event_type": event_type, "content": content})
        if event_type == "abort" and self.script.get("trigger_abort_after_ms") is not None:
            call_id = self.abort_call_id
            matching = [item for item in self.report["tool_results"] if item["tool_call_id"] == call_id]
            verified = (
                call_id is not None
                and len(matching) == 1
                and matching[0]["payload"].get("aborted") is True
                and self.report["abort_triggered"]
            )
            self.report["abort_verified"] = verified
            if not verified:
                self.fail("abort was not settled exactly once before standalone_event")
            await self.send({"type": "response.unit.committed", "input_id": self.last_input_id()})
            self.report["script_complete"] = True
            self.save()

    async def handle_message(self, message: dict[str, Any]) -> None:
        event_type = message.get("type")
        if not isinstance(event_type, str):
            self.fail("frame type must be a string")
        if not self.initialized and event_type != "session.init":
            self.fail("the first frame must be session.init")
        if event_type == "session.init":
            await self.handle_init(message)
        elif event_type == "input.append":
            await self.handle_append(message)
        elif event_type == "input.tool_result":
            await self.handle_tool_result(message)
        elif event_type == "input.standalone_event":
            await self.handle_standalone(message)
        elif event_type == "session.close":
            self.closed = True
        else:
            self.fail(f"unknown inbound frame type: {event_type}")

    async def run(self) -> None:
        while not self.closed:
            try:
                incoming = await self.ws.receive_message()
            except EOFError:
                if not self.initialized:
                    self.fail("connection closed before session.init")
                break
            if incoming is None:
                if not self.initialized:
                    self.fail("connection closed before session.init")
                break
            opcode, payload = incoming
            if opcode != 1:
                self.fail("only UTF-8 text JSON frames are accepted", 1003)
            try:
                message = json.loads(payload.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError) as exc:
                raise ProtocolFailure("frame must contain UTF-8 JSON", 1007) from exc
            if not isinstance(message, dict):
                raise ProtocolFailure("frame JSON must be an object", 1007)
            await self.handle_message(message)
        if self.abort_task is not None:
            self.abort_task.cancel()


class MockServer:
    def __init__(self, args: argparse.Namespace) -> None:
        self.args = args
        self.script = load_script(args.script_json)
        if self.script.get("trigger_abort_after_ms") is not None and args.control_socket is None:
            raise ValueError("trigger_abort_after_ms requires --control-socket")
        self.report_path = args.report_out
        self.report = initial_report()
        self.report["trigger_abort_after_ms"] = self.script.get("trigger_abort_after_ms")
        self.active = False
        self.server: asyncio.AbstractServer | None = None

    async def handle_client(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        if self.active:
            writer.write(b"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n")
            await writer.drain()
            writer.close()
            return
        self.active = True
        websocket: WebSocket | None = None
        session: MockSession | None = None
        try:
            websocket = await read_handshake(reader, writer)
            session = MockSession(
                websocket,
                self.script,
                self.report,
                self.report_path,
                self.args.control_socket,
            )
            await session.run()
        except EOFError:
            pass
        except ProtocolFailure as exc:
            self.report["protocol_valid"] = False
            self.report["errors"].append(str(exc))
            self.save()
            if websocket is not None:
                await websocket.close(exc.close_code, str(exc)[:120])
        except (ConnectionError, BrokenPipeError, asyncio.IncompleteReadError):
            pass
        except Exception as exc:  # keep the report useful for harness debugging
            if session is not None:
                session.report["protocol_valid"] = False
                session.report["errors"].append(f"server error: {type(exc).__name__}: {exc}")
                session.save()
            if websocket is not None:
                await websocket.close(1011, "internal server error")
        finally:
            self.active = False
            if websocket is not None:
                try:
                    await websocket.close(1000)
                except (ConnectionError, BrokenPipeError):
                    pass
            writer.close()
            try:
                await writer.wait_closed()
            except (ConnectionError, BrokenPipeError):
                pass
            self.save()

    def save(self) -> None:
        write_report(self.report_path, self.report)

    async def run(self) -> None:
        self.save()
        self.server = await asyncio.start_server(self.handle_client, self.args.host, self.args.port)
        if self.server.sockets:
            self.report["port"] = self.server.sockets[0].getsockname()[1]
        self.report["listening"] = True
        self.save()
        try:
            async with self.server:
                await self.server.serve_forever()
        finally:
            self.report["listening"] = False
            self.save()


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=9000)
    parser.add_argument("--script-json", type=Path, required=True)
    parser.add_argument("--report-out", type=Path, required=True)
    parser.add_argument("--control-socket", type=Path)
    args = parser.parse_args(argv)
    if not 0 <= args.port <= 65535:
        parser.error("--port must be between 0 and 65535")
    return args


async def async_main(args: argparse.Namespace) -> None:
    server = MockServer(args)
    await server.run()


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        asyncio.run(async_main(args))
    except KeyboardInterrupt:
        return 0
    except (OSError, ValueError, json.JSONDecodeError) as exc:
        print(f"mock server startup failed: {exc}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
