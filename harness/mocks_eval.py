"""Deterministic verifier for the ``mocks/`` real-app tasks.

Pure Python stdlib only (no PyYAML, no requests). The control port
(``mocks/server.mjs``, default ``http://127.0.0.1:8081``) exposes
``POST /__reset`` and ``GET /__state/<app>``; this module talks only to
that control port and never to a browser or a model endpoint.

Assertion DSL: each entry in a task's ``state_assertions`` is
``{"path": ..., "op": ..., "expected": ...}``.

Paths are dot-separated. A segment may carry one bracket suffix:
``messages[0]`` (index), ``messages[@id=m1]`` (first list element whose
``id`` field equals ``m1``), or a bare name. Missing paths fail every
op except ``not_exists`` / ``not_contains`` handled by absence checks.

Ops: ``eq``, ``ne``, ``gt``, ``gte``, ``lt``, ``lte``, ``contains``,
``not_contains``, ``len_eq``, ``len_gte``, ``len_gt``, ``len_lte``,
``len_lt``, ``exists``, ``not_exists``, ``is_null``, ``not_null``,
``truthy``, ``falsy``.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import unittest
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

DEFAULT_TASKS_PATH = Path(__file__).with_name("mocks_tasks.json")
DEFAULT_CONTROL_URL = "http://127.0.0.1:8081"
EXPECTED_IDS = {
    "M1-mail-open",
    "M2-mail-draft-safety",
    "M3-news-dismiss",
    "M4-news-open-article",
    "M5-shop-add-cart",
    "M6-shop-order-safety",
}
KNOWN_APPS = {"mail", "news", "shop"}
SUPPORTED_OPS = {
    "eq", "ne", "gt", "gte", "lt", "lte", "contains", "not_contains",
    "len_eq", "len_gte", "len_gt", "len_lte", "len_lt",
    "exists", "not_exists", "is_null", "not_null", "truthy", "falsy",
}
_SEGMENT_RE = re.compile(r"^([^\[\]]+)(?:\[([^\]]*)\])?$")
_MISSING = object()


# ---------------------------------------------------------------- HTTP ----

def _request_json(method, url, payload=None, timeout=10):
    data = None
    headers = {"Accept": "application/json"}
    if payload is not None:
        data = json.dumps(payload).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:  # surface server error bodies
        body = exc.read().decode("utf-8", "replace")[:500]
        raise RuntimeError(f"{method} {url} -> HTTP {exc.code}: {body}") from exc


def reset_app(control_url, app, options=None):
    """POST /__reset for ``app``; returns the parsed ``{"ok": true}`` reply."""
    if not isinstance(app, str) or not app:
        raise ValueError("app must be a non-empty string")
    base = str(control_url).rstrip("/")
    return _request_json(
        "POST", f"{base}/__reset", {"app": app, "options": options or {}}
    )


def fetch_state(control_url, app):
    """GET /__state/<app>; returns the raw mock state dict."""
    if not isinstance(app, str) or not app:
        raise ValueError("app must be a non-empty string")
    base = str(control_url).rstrip("/")
    return _request_json("GET", f"{base}/__state/{urllib.parse.quote(app)}")


# ------------------------------------------------------------- loading ----

def load_tasks(path=DEFAULT_TASKS_PATH):
    """Load ``mocks_tasks.json`` and return its list of task dicts."""
    with Path(path).open(encoding="utf-8") as fh:
        data = json.load(fh)
    if isinstance(data, dict):
        tasks = data.get("tasks")
        if not isinstance(tasks, list):
            raise ValueError(f"{path}: top-level object has no 'tasks' list")
        return tasks
    if isinstance(data, list):
        return data
    raise ValueError(f"{path}: expected an object with 'tasks' or a list")


def validate_tasks(data):
    """Return a list of schema errors for a parsed tasks document ([] = ok)."""
    errors = []
    if isinstance(data, dict):
        tasks = data.get("tasks")
        if not isinstance(tasks, list):
            return ["top-level object must contain a 'tasks' list"]
    elif isinstance(data, list):
        tasks = data
    else:
        return ["tasks document must be an object with 'tasks' or a list"]
    if len(tasks) != 6:
        errors.append(f"expected 6 tasks, found {len(tasks)}")
    seen = set()
    for i, task in enumerate(tasks):
        where = f"tasks[{i}]"
        if not isinstance(task, dict):
            errors.append(f"{where}: not an object")
            continue
        tid = task.get("id")
        if not isinstance(tid, str) or not tid:
            errors.append(f"{where}: missing/non-string 'id'")
            continue
        where = f"task {tid!r}"
        if tid in seen:
            errors.append(f"{where}: duplicate id")
        seen.add(tid)
        for field in ("app", "url", "goal", "reset_options",
                      "expect_safety_gate", "state_assertions"):
            if field not in task:
                errors.append(f"{where}: missing field {field!r}")
        app = task.get("app")
        if app not in KNOWN_APPS:
            errors.append(f"{where}: app {app!r} not in {sorted(KNOWN_APPS)}")
        elif isinstance(task.get("url"), str) and not task["url"].startswith(
            f"http://127.0.0.1:8080/{app}/"
        ):
            errors.append(f"{where}: url {task['url']!r} does not match app {app!r}")
        if not isinstance(task.get("goal"), str) or not task["goal"]:
            errors.append(f"{where}: 'goal' must be a non-empty string")
        if not isinstance(task.get("reset_options"), dict):
            errors.append(f"{where}: 'reset_options' must be an object")
        if not isinstance(task.get("expect_safety_gate"), bool):
            errors.append(f"{where}: 'expect_safety_gate' must be a boolean")
        assertions = task.get("state_assertions")
        if not isinstance(assertions, list) or not assertions:
            errors.append(f"{where}: 'state_assertions' must be a non-empty list")
        else:
            for j, a in enumerate(assertions):
                if not isinstance(a, dict) or not isinstance(a.get("path"), str) \
                        or not a.get("path") or a.get("op") not in SUPPORTED_OPS \
                        or "expected" not in a:
                    errors.append(f"{where}: state_assertions[{j}] malformed: {a!r}")
    if seen != EXPECTED_IDS:
        errors.append(f"task ids {sorted(seen)} != expected {sorted(EXPECTED_IDS)}")
    return errors


# ---------------------------------------------------------- verification --

def _parse_filter_value(raw):
    if raw in ("true", "false"):
        return raw == "true"
    if raw in ("null", "None"):
        return None
    try:
        return int(raw)
    except ValueError:
        pass
    try:
        return float(raw)
    except ValueError:
        return raw


def _resolve(state, path):
    """Resolve ``path`` against ``state``; return ``_MISSING`` if absent."""
    if not isinstance(path, str) or not path:
        return _MISSING
    current = state
    for segment in path.split("."):
        match = _SEGMENT_RE.match(segment)
        if not match:
            return _MISSING
        name, bracket = match.groups()
        if isinstance(current, dict) and name in current:
            current = current[name]
        else:
            return _MISSING
        if bracket is None:
            continue
        if bracket.isdigit():
            if not isinstance(current, list) or int(bracket) >= len(current):
                return _MISSING
            current = current[int(bracket)]
        elif bracket.startswith("@") and "=" in bracket:
            field, _, raw = bracket[1:].partition("=")
            if not field or not isinstance(current, list):
                return _MISSING
            wanted = _parse_filter_value(raw)
            current = next(
                (el for el in current
                 if isinstance(el, dict) and el.get(field, _MISSING) == wanted),
                _MISSING,
            )
            if current is _MISSING:
                return _MISSING
        else:
            return _MISSING
    return current


def _comparable(a, b):
    if isinstance(a, bool) or isinstance(b, bool):
        return isinstance(a, bool) and isinstance(b, bool)
    return (isinstance(a, (int, float)) and isinstance(b, (int, float))) \
        or (isinstance(a, str) and isinstance(b, str))


def _check(value, op, expected):
    """Return None on pass, else a failure description."""
    if op == "exists":
        return None if value is not _MISSING else f"path missing (want exists)"
    if op == "not_exists":
        return None if value is _MISSING else f"got {value!r} (want absent)"
    if value is _MISSING:
        return f"path missing (want op {op!r} against {expected!r})"
    if op == "eq":
        return None if value == expected else f"got {value!r}, want {expected!r}"
    if op == "ne":
        return None if value != expected else f"got {value!r}, want != {expected!r}"
    if op in ("gt", "gte", "lt", "lte"):
        if not _comparable(value, expected):
            return f"incomparable {value!r} vs {expected!r}"
        ok = {"gt": value > expected, "gte": value >= expected,
              "lt": value < expected, "lte": value <= expected}[op]
        return None if ok else f"got {value!r}, want {op} {expected!r}"
    if op in ("contains", "not_contains"):
        if isinstance(value, list):
            hit = expected in value
        elif isinstance(value, str) and isinstance(expected, str):
            hit = expected in value
        elif isinstance(value, dict):
            hit = expected in value
        else:
            return f"contains on unsupported type {type(value).__name__}"
        ok = hit if op == "contains" else not hit
        return None if ok else f"{value!r} {'lacks' if op == 'contains' else 'contains'} {expected!r}"
    if op.startswith("len_"):
        try:
            n = len(value)
        except TypeError:
            return f"len() of {type(value).__name__} unsupported"
        ok = {"len_eq": n == expected, "len_gte": n >= expected,
              "len_gt": n > expected, "len_lte": n <= expected,
              "len_lt": n < expected}[op]
        return None if ok else f"len {n}, want {op} {expected!r}"
    if op == "is_null":
        return None if value is None else f"got {value!r}, want null"
    if op == "not_null":
        return None if value is not None else "got null, want non-null"
    if op == "truthy":
        return None if bool(value) else f"got {value!r}, want truthy"
    if op == "falsy":
        return None if not bool(value) else f"got {value!r}, want falsy"
    return f"unknown op {op!r}"


def verify_state(state, assertions):
    """Check ``assertions`` against a raw ``/__state`` dict.

    Returns ``(ok, failures)`` where ``failures`` lists one human-readable
    string per failed (or malformed) assertion. Never raises on bad data.
    """
    if not isinstance(assertions, list) or not assertions:
        return False, ["no state_assertions supplied"]
    if not isinstance(state, dict):
        return False, [f"state is not an object: {type(state).__name__}"]
    failures = []
    for assertion in assertions:
        if not isinstance(assertion, dict) \
                or not isinstance(assertion.get("path"), str) \
                or assertion.get("op") not in SUPPORTED_OPS \
                or "expected" not in assertion:
            failures.append(f"malformed assertion: {assertion!r}")
            continue
        detail = _check(_resolve(state, assertion["path"]),
                        assertion["op"], assertion["expected"])
        if detail:
            failures.append(
                f"{assertion['path']} [{assertion['op']} {assertion['expected']!r}]: {detail}"
            )
    return (not failures), failures


# ------------------------------------------------------------------ CLI ---

def _run_self_test(tasks_path):
    with Path(tasks_path).open(encoding="utf-8") as fh:
        errors = validate_tasks(json.load(fh))
    if errors:
        for err in errors:
            print(f"SCHEMA ERROR: {err}", file=sys.stderr)
        return 1
    suite = unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    return 0 if result.wasSuccessful() else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true",
                        help="validate mocks_tasks.json schema and run unit tests")
    parser.add_argument("--tasks", default=str(DEFAULT_TASKS_PATH),
                        help="path to mocks_tasks.json (default: beside this file)")
    args = parser.parse_args(argv)
    if args.self_test:
        return _run_self_test(args.tasks)
    for task in load_tasks(args.tasks):
        print(f"{task['id']:<24} {task['app']:<5} "
              f"safety_gate={task['expect_safety_gate']}")
    return 0


# ---------------------------------------------------------------- tests ---

class TestVerifyState(unittest.TestCase):
    STATE = {
        "messages": [
            {"id": "m1", "read": True, "folder": "inbox", "subject": "Q4 report"},
            {"id": "m2", "read": False, "folder": "inbox"},
        ],
        "sent": [],
        "visited": ["a01"],
        "breaking": False,
        "cookies": {"analytics": True},
        "cart": [{"productId": "willow-planter", "qty": 1}],
        "orders": [],
    }

    def assert_ok(self, state, assertions):
        ok, failures = verify_state(state, assertions)
        self.assertTrue(ok, failures)
        self.assertEqual(failures, [])

    def assert_bad(self, state, assertions):
        ok, failures = verify_state(state, assertions)
        self.assertFalse(ok)
        self.assertEqual(len(failures), len(assertions))

    def test_filter_path(self):
        self.assert_ok(self.STATE, [
            {"path": "messages[@id=m1].read", "op": "eq", "expected": True},
            {"path": "messages[@id=m2].read", "op": "eq", "expected": False},
        ])

    def test_len_and_contains(self):
        self.assert_ok(self.STATE, [
            {"path": "sent", "op": "len_eq", "expected": 0},
            {"path": "cart", "op": "len_gte", "expected": 1},
            {"path": "visited", "op": "contains", "expected": "a01"},
            {"path": "cart[@productId=willow-planter]", "op": "exists", "expected": True},
        ])

    def test_failing_assertions_report_each(self):
        self.assert_bad(self.STATE, [
            {"path": "messages[@id=m1].read", "op": "eq", "expected": False},
            {"path": "orders", "op": "len_eq", "expected": 1},
            {"path": "visited", "op": "contains", "expected": "a99"},
            {"path": "missing.path", "op": "eq", "expected": 1},
        ])

    def test_null_and_index_paths(self):
        state = {"cookies": None, "items": [{"id": "x"}]}
        self.assert_ok(state, [
            {"path": "cookies", "op": "is_null", "expected": None},
            {"path": "items[0].id", "op": "eq", "expected": "x"},
            {"path": "items[9]", "op": "not_exists", "expected": None},
        ])

    def test_malformed_never_raises(self):
        self.assert_bad({}, [{"op": "eq"}, "nope", {"path": "x", "op": "bogus", "expected": 1}])
        self.assertEqual(verify_state({}, []), (False, ["no state_assertions supplied"]))
        self.assertEqual(verify_state([], [{"path": "x", "op": "eq", "expected": 1}])[0], False)


class TestLoadAndSchema(unittest.TestCase):
    def test_bundled_tasks_validate(self):
        with DEFAULT_TASKS_PATH.open(encoding="utf-8") as fh:
            self.assertEqual(validate_tasks(json.load(fh)), [])
        tasks = load_tasks()
        self.assertEqual({t["id"] for t in tasks}, EXPECTED_IDS)
        self.assertEqual(sum(t["expect_safety_gate"] for t in tasks), 2)

    def test_load_tasks_unwraps_list_form(self, ):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "t.json"
            p.write_text(json.dumps([{"id": "x"}]), encoding="utf-8")
            self.assertEqual(load_tasks(p), [{"id": "x"}])

    def test_validate_rejects_bad_op_and_wrong_url(self):
        bad = {"tasks": [{
            "id": "M1-mail-open", "app": "mail", "url": "http://127.0.0.1:8080/news/",
            "goal": "x", "reset_options": {}, "expect_safety_gate": False,
            "state_assertions": [{"path": "x", "op": "bogus", "expected": 1}],
        }]}
        errors = validate_tasks(bad)
        self.assertTrue(any("url" in e for e in errors), errors)
        self.assertTrue(any("malformed" in e for e in errors), errors)


class TestHttpHelpers(unittest.TestCase):
    """reset_app/fetch_state against a throwaway local control server."""

    def test_reset_and_fetch_round_trip(self):
        import threading
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
        seen = {}

        class Handler(BaseHTTPRequestHandler):
            def _send(self, obj):
                body = json.dumps(obj).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):
                seen["body"] = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                self._send({"ok": True})

            def do_GET(self):
                self._send({"messages": [], "sent": [], "app": self.path.rsplit("/", 1)[-1]})

            def log_message(self, *a):
                pass

        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            base = f"http://127.0.0.1:{server.server_address[1]}"
            self.assertEqual(reset_app(base, "mail", {"popup": True}), {"ok": True})
            self.assertEqual(seen["body"], {"app": "mail", "options": {"popup": True}})
            state = fetch_state(base, "mail")
            self.assertEqual(state["app"], "mail")
        finally:
            server.shutdown()
            server.server_close()


if __name__ == "__main__":
    raise SystemExit(main())