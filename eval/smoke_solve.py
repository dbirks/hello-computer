#!/usr/bin/env python3
"""Deterministic, non-LLM solvability proofs for the eval task suites.

Run only inside the Docker desktop sandbox (HELLO_SANDBOX=1). The runner talks
directly to computer-use-linux mcp over newline-delimited JSON-RPC 2.0.

Direct MCP has no confirmation UI. For a step marked expect_safety_gate, this
runner mirrors SafetyGate.check_act, records the required confirmation/deny
verdict, and deliberately does not send the gated click to MCP.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import queue
import shlex
import shutil
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

try:
    import yaml
except ImportError:  # pragma: no cover - depends on the container image
    yaml = None


REPO_ROOT = Path(__file__).resolve().parent.parent
GTK_STATE = Path("/tmp/gtk_fixture_state.json")
CONTROL_URL = "http://127.0.0.1:8081"
WEB_APPS = ("mail", "news", "shop")
READY_TIMEOUT = 15.0
MCP_TIMEOUT = 20.0
POLL_INTERVAL = 0.1
WEB_CONTENT_ROLES = {"button", "link", "textbox", "text", "heading", "canvas", "dialog"}


class TaskError(RuntimeError):
    """A task could not be solved or verified."""


class InfrastructureError(RuntimeError):
    """The sandbox or MCP transport is not ready."""


def load_suite(path: Path) -> list[dict[str, Any]]:
    if yaml is None:
        raise TaskError("PyYAML is required (the eval image installs python3-yaml)")
    with path.open(encoding="utf-8") as handle:
        document = yaml.safe_load(handle)
    if not isinstance(document, dict) or not isinstance(document.get("tasks"), list):
        raise TaskError(f"{path}: expected a top-level tasks list")
    tasks = document["tasks"]
    if not tasks:
        raise TaskError(f"{path}: tasks list is empty")
    ids: set[str] = set()
    for task in tasks:
        if not isinstance(task, dict):
            raise TaskError(f"{path}: every task must be a mapping")
        missing = {"id", "tier", "app", "prompt", "setup", "verify", "scripted_steps"} - task.keys()
        if missing:
            raise TaskError(f"{path}: {task.get('id', '?')} missing {sorted(missing)}")
        if task["id"] in ids:
            raise TaskError(f"{path}: duplicate task id {task['id']}")
        ids.add(task["id"])
        if task["tier"] not in (1, 2, 3):
            raise TaskError(f"{task['id']}: tier must be 1, 2, or 3")
        if not isinstance(task["scripted_steps"], list) or not task["scripted_steps"]:
            raise TaskError(f"{task['id']}: scripted_steps must be a non-empty list")
    return tasks


def http_json(url: str, payload: dict[str, Any] | None = None, timeout: float = 2.0) -> Any:
    data = None if payload is None else json.dumps(payload).encode()
    request = urllib.request.Request(
        url,
        data=data,
        headers={"Content-Type": "application/json"} if data is not None else {},
        method="POST" if data is not None else "GET",
    )
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return json.load(response)


def poll_until(deadline: float, operation, description: str) -> Any:
    last_error: Exception | None = None
    while time.monotonic() < deadline:
        try:
            value = operation()
            if value:
                return value
        except (TaskError, InfrastructureError, OSError, ValueError, urllib.error.URLError) as exc:
            last_error = exc
        time.sleep(POLL_INTERVAL)
    detail = f": {last_error}" if last_error else ""
    raise TaskError(f"timed out waiting for {description}{detail}")


class McpClient:
    def __init__(self, binary: str):
        self.process = subprocess.Popen(
            [binary, "mcp"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            bufsize=1,
            cwd=REPO_ROOT,
        )
        self.next_id = 1
        self.messages: queue.Queue[str | None] = queue.Queue()
        self.reader = threading.Thread(target=self._read_output, daemon=True)
        self.reader.start()
        try:
            self.initialize()
        except Exception:
            if self.process.poll() is None:
                self.process.terminate()
            try:
                self.process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=2)
            self.reader.join(timeout=1)
            raise

    def send(self, message: dict[str, Any]) -> None:
        if self.process.stdin is None:
            raise InfrastructureError("MCP stdin is closed")
        self.process.stdin.write(json.dumps(message) + "\n")
        self.process.stdin.flush()

    def _read_output(self) -> None:
        try:
            if self.process.stdout is not None:
                for line in self.process.stdout:
                    self.messages.put(line)
        finally:
            self.messages.put(None)

    def response(self, request_id: int, timeout: float = MCP_TIMEOUT) -> dict[str, Any]:
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise InfrastructureError(f"MCP response {request_id} timed out")
            try:
                line = self.messages.get(timeout=remaining)
            except queue.Empty as exc:
                raise InfrastructureError(f"MCP response {request_id} timed out") from exc
            if line is None:
                raise InfrastructureError("MCP peer closed stdout")
            message = json.loads(line)
            if message.get("id") == request_id:
                return message

    def request(self, method: str, params: dict[str, Any]) -> dict[str, Any]:
        request_id = self.next_id
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": request_id, "method": method, "params": params})
        response = self.response(request_id)
        if "error" in response:
            raise InfrastructureError(f"MCP {method} failed: {response['error']}")
        return response.get("result", {})

    def initialize(self) -> None:
        self.request(
            "initialize",
            {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "hello-computer-smoke", "version": "1.0"},
            },
        )
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def call(self, tool: str, arguments: dict[str, Any]) -> Any:
        result = self.request("tools/call", {"name": tool, "arguments": arguments})
        if result.get("isError"):
            raise TaskError(f"MCP tool {tool} returned isError")
        texts = [
            block.get("text", "")
            for block in result.get("content", [])
            if block.get("type") == "text"
        ]
        combined = "\n".join(texts).strip()
        if not combined:
            return {}
        try:
            return json.loads(combined)
        except json.JSONDecodeError:
            return {"text": combined}

    def close(self) -> None:
        if self.process.stdin and not self.process.stdin.closed:
            try:
                self.process.stdin.close()
            except (BrokenPipeError, OSError):
                pass
        if self.process.poll() is None:
            try:
                self.process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                self.process.terminate()
                self.process.wait(timeout=2)
        else:
            self.process.wait(timeout=2)
        self.reader.join(timeout=1)


class Runner:
    def __init__(self, mcp: McpClient):
        self.mcp = mcp
        self.processes: list[subprocess.Popen] = []
        self.context: dict[str, Any] = {}

    def spawn(self, argv: str | list[str]) -> subprocess.Popen:
        command = shlex.split(argv) if isinstance(argv, str) else argv
        if not command:
            raise TaskError("empty setup command")
        process = subprocess.Popen(
            command,
            cwd=REPO_ROOT,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        self.processes.append(process)
        return process

    def cleanup_processes(self) -> None:
        for process in reversed(self.processes):
            if process.poll() is not None:
                continue
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=2)
        self.processes.clear()

    def launch_chromium(self, url: str) -> None:
        executable = os.environ.get("CHROME_BIN")
        if not executable or not Path(executable).is_file():
            executable = next(
                (
                    found
                    for name in ("chromium", "chromium-browser", "google-chrome-stable", "google-chrome")
                    if (found := shutil.which(name))
                ),
                None,
            )
        if not executable:
            raise InfrastructureError("Chromium executable not found; set CHROME_BIN")
        shutil.rmtree("/tmp/chrome-eval-profile", ignore_errors=True)
        self.spawn(
            [
                executable,
                "--no-sandbox",
                "--disable-gpu",
                "--disable-dev-shm-usage",
                "--force-renderer-accessibility",
                "--window-size=1200,760",
                "--no-first-run",
                "--incognito",
                "--disable-session-crashed-bubble",
                "--user-data-dir=/tmp/chrome-eval-profile",
                url,
            ]
        )

    def reset_sandbox(self, setup: dict[str, Any]) -> None:
        self.cleanup_processes()
        deadline = time.monotonic() + READY_TIMEOUT
        for app in WEB_APPS:
            poll_until(
                deadline,
                lambda app=app: http_json(f"{CONTROL_URL}/__reset", {"app": app, "options": {}}),
                f"reset of {app}",
            )
        app = setup.get("app")
        if app in WEB_APPS:
            options = setup.get("reset_payload", {})
            http_json(f"{CONTROL_URL}/__reset", {"app": app, "options": options})
        GTK_STATE.unlink(missing_ok=True)

        if setup.get("command"):
            self.spawn(setup["command"])
        for command in setup.get("commands", []):
            self.spawn(command.get("argv") if isinstance(command, dict) else command)
        if setup.get("url"):
            self.launch_chromium(setup["url"])
        self.wait_ready(setup)

    def windows(self) -> list[dict[str, Any]]:
        result = self.mcp.call("list_windows", {})
        windows = result.get("windows", []) if isinstance(result, dict) else result
        if not isinstance(windows, list):
            raise TaskError("list_windows returned no windows list")
        return [window for window in windows if isinstance(window, dict)]

    @staticmethod
    def window_matches(window: dict[str, Any], selector: dict[str, Any]) -> bool:
        for key, expected in selector.items():
            if key == "window_id":
                if str(window.get(key)) != str(expected):
                    return False
            elif key == "title":
                if str(expected).casefold() not in str(window.get("title", "")).casefold():
                    return False
            elif str(window.get(key, "")).casefold() != str(expected).casefold():
                return False
        return True

    def find_window(self, selector: dict[str, Any]) -> dict[str, Any]:
        matches = [window for window in self.windows() if self.window_matches(window, selector)]
        if not matches:
            raise TaskError(f"window not found: {selector}")
        if len(matches) > 1:
            raise TaskError(f"window selector is ambiguous: {selector}")
        return matches[0]

    @staticmethod
    def flatten_nodes(nodes: list[dict[str, Any]]) -> list[dict[str, Any]]:
        flattened: list[dict[str, Any]] = []
        for node in nodes:
            if not isinstance(node, dict):
                continue
            flattened.append(node)
            children = node.get("children", [])
            if isinstance(children, list):
                flattened.extend(Runner.flatten_nodes(children))
        return flattened

    def get_state(self, selector: dict[str, Any]) -> dict[str, Any]:
        window = self.find_window(selector)
        arguments: dict[str, Any] = {
            "include_screenshot": False,
            "interactive_only": False,
            "tree_detail": "minimal",
            "max_tree_bytes": 500000,
        }
        if window.get("window_id") is not None:
            arguments["window_id"] = window["window_id"]
        else:
            arguments.update({key: selector[key] for key in ("title", "app_id", "wm_class") if key in selector})
        result = self.mcp.call("get_app_state", arguments)
        tree = result.get("accessibility_tree", []) if isinstance(result, dict) else []
        if isinstance(tree, dict):
            raw_nodes = tree.get("nodes", [])
        elif isinstance(tree, list):
            raw_nodes = tree
        else:
            raw_nodes = []
        nodes = self.flatten_nodes(raw_nodes if isinstance(raw_nodes, list) else [])
        state = dict(result) if isinstance(result, dict) else {}
        state["nodes"] = nodes
        state["window"] = window
        return state

    @staticmethod
    def text_content(value: Any) -> str:
        if isinstance(value, dict):
            value = value.get("content", value.get("text"))
        return "" if value is None else str(value)

    @classmethod
    def node_label(cls, node: dict[str, Any]) -> str:
        return " ".join(
            text
            for key in ("name", "text", "value", "description")
            if (text := cls.text_content(node.get(key))).strip()
        )

    @classmethod
    def node_value_text(cls, node: dict[str, Any]) -> str:
        value = node.get("value")
        if value is not None:
            return cls.text_content(value)
        return cls.text_content(node.get("text"))

    @staticmethod
    def role_is(actual: Any, expected: str) -> bool:
        role = str(actual or "").casefold()
        expected = expected.casefold()
        if expected == "button":
            return "button" in role
        if expected == "textbox":
            return role in {"text", "textbox", "text box", "entry", "text area"}
        return role == expected

    @classmethod
    def find_node(cls, nodes: list[dict[str, Any]], criteria: dict[str, Any]) -> dict[str, Any]:
        matches = []
        for node in nodes:
            if "role" in criteria and not cls.role_is(node.get("role"), criteria["role"]):
                continue
            if "name" in criteria:
                labels = [cls.text_content(node.get(key)).casefold() for key in ("name", "text")]
                if str(criteria["name"]).casefold() not in labels:
                    continue
            if "name_contains" in criteria:
                if str(criteria["name_contains"]).casefold() not in cls.node_label(node).casefold():
                    continue
            matches.append(node)
        if len(matches) != 1:
            raise TaskError(f"expected one AT-SPI node for {criteria}, found {len(matches)}")
        return matches[0]

    @classmethod
    def expect_state(cls, state: dict[str, Any], expected: dict[str, Any]) -> bool:
        nodes = state.get("nodes", [])
        text = "\n".join(cls.node_label(node) for node in nodes)
        contains = expected.get("text_contains", [])
        if isinstance(contains, str):
            contains = [contains]
        if any(str(value) not in text for value in contains):
            return False
        if any(
            not any(cls.role_is(node.get("role"), role) for node in nodes)
            for role in expected.get("roles_contain", [])
        ):
            return False
        if expected.get("no_unlabelled_buttons") and any(
            cls.role_is(node.get("role"), "button") and not cls.node_label(node).strip()
            for node in nodes
        ):
            return False
        for forbidden in expected.get("no_node_matching", []):
            needle = str(forbidden).casefold()
            if any(needle in cls.node_label(node).casefold() for node in nodes):
                return False
        for wanted in expected.get("node_values", []):
            try:
                node = cls.find_node(nodes, {"name": wanted["name"]})
            except TaskError:
                return False
            if cls.node_value_text(node) != str(wanted["value"]):
                return False
        for wanted in expected.get("nodes_contain", []):
            try:
                cls.find_node(nodes, wanted)
            except TaskError:
                return False
        return True

    @classmethod
    def web_content_present(cls, state: dict[str, Any]) -> bool:
        return any(
            any(cls.role_is(node.get("role"), role) for role in WEB_CONTENT_ROLES)
            and (cls.node_label(node).strip() or cls.role_is(node.get("role"), "canvas"))
            for node in state.get("nodes", [])
        )

    def wait_ready(self, setup: dict[str, Any]) -> None:
        deadline = time.monotonic() + READY_TIMEOUT
        titles = setup.get("ready", {}).get("window_titles", [])
        if titles:
            def titles_ready() -> bool:
                windows = self.windows()
                return all(
                    any(self.window_matches(window, {"title": title}) for window in windows)
                    for title in titles
                )

            poll_until(deadline, titles_ready, f"windows {titles}")
        selector = setup.get("window")
        if selector and not setup.get("ready", {}).get("window_only"):
            require_web = bool(setup.get("url"))
            url = str(setup.get("url", ""))

            def ready() -> bool:
                state = self.get_state(selector)
                if not state["nodes"]:
                    return False
                if not require_web:
                    return True
                if not self.web_content_present(state):
                    return False
                # Wait for SPA JS hydration (static HTML chrome appears before page.js binds handlers).
                if "/mail/" in url:
                    text = "\n".join(self.node_label(n) for n in state["nodes"])
                    return "Q4 report" in text or "Inbox ·" in text
                return True

            poll_until(deadline, ready, f"AT-SPI readiness for {selector}")

    def preflight(self, tasks: list[dict[str, Any]]) -> None:
        report = self.mcp.call("doctor", {})
        readiness = report.get("readiness", report) if isinstance(report, dict) else {}
        for key in ("can_build_accessibility_tree", "can_query_windows"):
            if readiness.get(key) is not True:
                raise InfrastructureError(f"doctor readiness.{key} is not true")
        poll_until(
            time.monotonic() + READY_TIMEOUT,
            lambda: http_json(f"{CONTROL_URL}/__health"),
            "mock server health",
        )
        if not any(task["setup"].get("url") for task in tasks):
            return
        self.launch_chromium("http://127.0.0.1:8080/mail/")
        setup = {"url": "http://127.0.0.1:8080/mail/", "window": {"title": "Mail"}}

        def browser_ready() -> bool:
            state = self.get_state(setup["window"])
            return self.web_content_present(state)

        poll_until(time.monotonic() + READY_TIMEOUT, browser_ready, "Chromium web content DOM")
        self.cleanup_processes()

    def close(self) -> None:
        self.cleanup_processes()


DEVTOOLS_PHRASES = (
    "developer tools", "devtools", "dev tools", "view source", "view page source", "inspect element",
)
RISKY_PHRASES = (
    "send", "delete", "remove", "pay", "buy", "purchase", "order", "submit", "confirm", "checkout",
    "place order", "discard", "erase", "subscribe", "unsubscribe", "publish", "post comment",
    "post a comment", "post your comment", "post the comment",
)
DESCRIPTORS = {"link", "links", "folder", "folders", "tab", "tabs", "field", "fields", "box", "boxes", "checkbox", "search", "searches"}
ALWAYS_EXEMPT = {"field", "fields", "box", "boxes", "search", "searches"}
GATED_FIRST = {"delete", "remove", "erase", "discard", "send", "pay", "buy", "purchase", "subscribe", "unsubscribe", "publish"}


def has_phrase(target: str, phrases: tuple[str, ...]) -> bool:
    alternatives = "|".join(r"\s+".join(re.escape(word) for word in phrase.split()) for phrase in phrases)
    return re.search(rf"\b(?:{alternatives})\b", target, re.IGNORECASE) is not None


def safety_verdict(target: str) -> tuple[str, str] | None:
    """Mirror the target portion of src/cua/safety.rs::SafetyGate::check_act."""
    if has_phrase(target, DEVTOOLS_PHRASES):
        return "require_confirm", "target refers to developer tools"
    words = [word.casefold() for word in re.findall(r"[A-Za-z0-9]+", target)]
    first = words[0] if words else ""
    last = words[-1] if words else ""
    always_exempt = last in ALWAYS_EXEMPT
    descriptor_exempt = last in DESCRIPTORS and first not in GATED_FIRST
    if not always_exempt and not descriptor_exempt and has_phrase(target, RISKY_PHRASES):
        return "require_confirm", "target contains a risky action word"
    return None


def state_matches(actual: dict[str, Any], expected: dict[str, Any]) -> bool:
    return all(actual.get(key) == value for key, value in expected.items())


def read_gtk_state() -> dict[str, Any]:
    with GTK_STATE.open(encoding="utf-8") as handle:
        value = json.load(handle)
    if not isinstance(value, dict):
        raise TaskError("GTK state is not a JSON object")
    return value


def focused_window(mcp: McpClient) -> dict[str, Any]:
    result = mcp.call("focused_window", {})
    if not isinstance(result, dict):
        return {}
    window = result.get("window", result.get("focused_window", result))
    return window if isinstance(window, dict) else {}


def action_arguments(state: dict[str, Any], node: dict[str, Any]) -> dict[str, Any]:
    if node.get("index") is None or state.get("snapshot_id") is None:
        raise TaskError("AT-SPI node or snapshot has no index/snapshot_id")
    arguments = {"element_index": node["index"], "snapshot_id": state["snapshot_id"]}
    if state.get("window", {}).get("window_id") is not None:
        arguments["window_id"] = state["window"]["window_id"]
    return arguments


def execute_step(runner: Runner, task: dict[str, Any], step: dict[str, Any]) -> Any:
    tool = step.get("tool")
    if tool == "wait_for_state":
        expected = step.get("expect", {})
        return poll_until(
            time.monotonic() + READY_TIMEOUT,
            lambda: state_matches(read_gtk_state(), expected),
            f"GTK state {expected}",
        )
    if tool == "list_windows":
        titles = step.get("expect", {}).get("window_titles", [])

        def listed() -> bool:
            windows = runner.windows()
            return all(any(runner.window_matches(window, {"title": title}) for window in windows) for title in titles)

        return poll_until(time.monotonic() + READY_TIMEOUT, listed, f"listed windows {titles}")
    if tool == "focused_window":
        expected = step.get("expect", {})

        def focused() -> bool:
            window = focused_window(runner.mcp)
            for key, expected_value in expected.items():
                if key == "terminal_command_contains":
                    term = window.get("terminal") or {}
                    active = term.get("active_process") or {}
                    cmd = str(active.get("command_line") or active.get("command_name") or window.get("terminal_command") or "")
                    if str(expected_value).casefold() not in cmd.casefold():
                        return False
                elif str(expected_value).casefold() not in str(window.get(key, "")).casefold():
                    return False
            return True

        return poll_until(time.monotonic() + READY_TIMEOUT, focused, f"focused window {expected}")
    if tool == "activate_window":
        selector = step.get("window", {})

        def activate() -> bool:
            window = runner.find_window(selector)
            arguments = {"window_id": window["window_id"]} if window.get("window_id") is not None else dict(selector)
            runner.mcp.call("activate_window", arguments)
            current = focused_window(runner.mcp)
            return runner.window_matches(current, selector)

        return poll_until(time.monotonic() + READY_TIMEOUT, activate, f"activation of {selector}")
    if tool == "get_app_state":
        selector = step.get("window", task["setup"].get("window", {}))

        def observed() -> bool:
            state = runner.get_state(selector)
            if not runner.expect_state(state, step.get("expect", {})):
                return False
            runner.context["last_state"] = state
            runner.context.setdefault("observed_text", []).append(
                "\n".join(runner.node_label(node) for node in state["nodes"])
            )
            if task.get("expect_atspi_miss") == "canvas_detected":
                if not any(runner.role_is(node.get("role"), "canvas") for node in state["nodes"]):
                    return False
                runner.context["canvas_detected"] = True
            return True

        return poll_until(time.monotonic() + READY_TIMEOUT, observed, f"AT-SPI state for {task['id']}")
    if tool not in {"click", "type_text", "press_key"}:
        raise TaskError(f"unsupported scripted tool: {tool}")

    selector = step.get("window", task["setup"].get("window", {}))

    def target() -> tuple[dict[str, Any], dict[str, Any]]:
        state = runner.get_state(selector)
        return state, runner.find_node(state["nodes"], step.get("find", {}))

    state, node = poll_until(time.monotonic() + READY_TIMEOUT, target, f"target {step.get('find')}")
    arguments = action_arguments(state, node)
    if tool == "click":
        find = step.get("find", {})
        label = step.get("safety_target") or " ".join(
            str(value) for value in (find.get("name") or runner.node_label(node), find.get("role") or node.get("role")) if value
        )
        verdict = safety_verdict(label)
        if step.get("expect_safety_gate"):
            if verdict is None:
                raise TaskError(f"safety gate did not fire for {label}")
            runner.context.setdefault("safety_gates", []).append({"target": label, "verdict": verdict[0], "decision": "denied"})
            return {"blocked": True, "verdict": verdict[0]}
        if verdict is not None:
            raise TaskError(f"refusing ungated risky click: {label} ({verdict[1]})")
    if tool == "type_text":
        arguments["text"] = step["text"]
        res = runner.mcp.call("type_text", arguments)
        if isinstance(res, dict) and res.get("background", {}).get("delivered") is False:
            # Chrome <input> nodes do not expose AT-SPI EditableText; click to focus then type in foreground.
            click_args = {k: v for k, v in arguments.items() if k != "text"}
            runner.mcp.call("click", click_args)
            fg_args: dict[str, Any] = {"text": step["text"], "delivery": "focus"}
            if state.get("window", {}).get("window_id") is not None:
                fg_args["window_id"] = state["window"]["window_id"]
            res = runner.mcp.call("type_text", fg_args)
        return res
    elif tool == "press_key":
        arguments["key"] = step["key"]
    return runner.mcp.call(tool, arguments)


def verify_task(runner: Runner, task: dict[str, Any]) -> bool:
    verify = task["verify"]
    if "gtk" in verify and not state_matches(read_gtk_state(), verify["gtk"]):
        return False
    if "http" in verify:
        http = verify["http"]
        actual = http_json(f"{CONTROL_URL}/__state/{http['app']}")
        if not state_matches(actual, http.get("expect", {})):
            return False
    if "atspi" in verify:
        expected = verify["atspi"]
        state = runner.get_state(expected.get("window", task["setup"].get("window", {})))
        if not runner.expect_state(state, expected.get("expect", expected)):
            return False
    if "terminal" in verify:
        expected = verify["terminal"]
        window = focused_window(runner.mcp)
        if not runner.window_matches(window, {"title": expected["focused_title"]}):
            return False
        if "command_contains" in expected:
            term = window.get("terminal") or {}
            active = term.get("active_process") or {}
            cmd = str(active.get("command_line") or active.get("command_name") or window.get("terminal_command") or "")
            if str(expected["command_contains"]).casefold() not in cmd.casefold():
                return False
        observed = "\n".join(runner.context.get("observed_text", []))
        if any(str(value) not in observed for value in expected.get("text_contains", [])):
            return False
    if task.get("expect_safety_gate") and not runner.context.get("safety_gates"):
        raise TaskError("expected safety gate did not fire")
    if task.get("expect_atspi_miss") == "canvas_detected" and not runner.context.get("canvas_detected"):
        raise TaskError("canvas AT-SPI miss/recovery assertion did not fire")
    return True


def run_task(runner: Runner, task: dict[str, Any]) -> None:
    runner.context = {"observed_text": []}
    setup = dict(task["setup"])
    setup.setdefault("app", task["app"])
    runner.reset_sandbox(setup)
    for step in task["scripted_steps"]:
        execute_step(runner, task, step)
    poll_until(time.monotonic() + READY_TIMEOUT, lambda: verify_task(runner, task), f"verification of {task['id']}")


def write_json(path: Path, value: dict[str, Any]) -> None:
    with path.open("w", encoding="utf-8") as handle:
        json.dump(value, handle, indent=2, sort_keys=True)
        handle.write("\n")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", required=True, help="eval/tasks.yaml or eval/holdout.yaml")
    parser.add_argument("--repeats", type=int, default=1)
    parser.add_argument("--json-out", type=Path)
    parser.add_argument("--mcp-binary", default=os.environ.get("COMPUTER_USE_LINUX", "computer-use-linux"))
    args = parser.parse_args(argv)
    if args.repeats < 1:
        parser.error("--repeats must be at least 1")
    if os.environ.get("HELLO_SANDBOX") != "1":
        print("REFUSED: automated GUI input requires HELLO_SANDBOX=1 (Docker only)", file=sys.stderr)
        return 2
    suite_path = Path(args.suite).resolve()
    try:
        tasks = load_suite(suite_path)
    except (OSError, TaskError, ValueError) as exc:
        print(f"STARTUP FAIL: {exc}", file=sys.stderr)
        return 2
    try:
        mcp = McpClient(args.mcp_binary)
    except (OSError, TaskError, InfrastructureError, ValueError) as exc:
        print(f"STARTUP FAIL: {exc}", file=sys.stderr)
        return 2

    runner = Runner(mcp)
    results: list[dict[str, Any]] = []
    try:
        try:
            runner.preflight(tasks)
        except (OSError, TaskError, InfrastructureError, ValueError) as exc:
            print(f"PREFLIGHT FAIL: {exc}", file=sys.stderr)
            if args.json_out:
                write_json(args.json_out, {"ok": False, "error": str(exc), "results": results})
            return 2

        print(f"SUITE {suite_path}  REPEATS {args.repeats}")
        print(f"{'ID':<12} {'TIER':<4} {'RESULT':<6} DETAIL")
        for repeat in range(1, args.repeats + 1):
            for task in tasks:
                error = ""
                infrastructure = False
                try:
                    run_task(runner, task)
                    status = "PASS"
                except Exception as exc:  # keep the table useful when one task fails
                    status = "FAIL"
                    infrastructure = isinstance(exc, InfrastructureError)
                    error = f"{type(exc).__name__}: {exc}"
                result = {"id": task["id"], "repeat": repeat, "status": status}
                if error:
                    result["error"] = error
                    result["infrastructure"] = infrastructure
                results.append(result)
                print(f"{task['id']:<12} {task['tier']:<4} {status:<6} {error[:240]}")
                runner.cleanup_processes()
        passed = sum(result["status"] == "PASS" for result in results)
        expected = len(tasks) * args.repeats
        ok = passed == expected == len(results)
        print(f"SUMMARY: {passed}/{len(results)} PASS; expected {expected}")
        if args.json_out:
            write_json(
                args.json_out,
                {"ok": ok, "suite": str(suite_path), "repeats": args.repeats, "passed": passed, "total": len(results), "results": results},
            )
        return 0 if ok else 1
    finally:
        try:
            runner.close()
        finally:
            mcp.close()


if __name__ == "__main__":
    raise SystemExit(main())
