#!/usr/bin/python3
"""Pretend to be the agent's socket so the GNOME extension shows its overlay.

The hello-computer extension connects to $XDG_RUNTIME_DIR/hello-computer.sock
as a client and draws a ring for every `action_exec` line it reads. This
script binds that socket, waits for the extension to connect (it retries
every two seconds), then sends sample action_exec lines. The parity check
captures the screen while the lines are flowing and compares the frames.

Usage: hello-socket-probe [--interval MS] [--count N] [--timeout SECONDS]
Exit codes: 0 sent everything, 3 the extension never connected.
"""

import argparse
import json
import os
import socket
import sys
import time

SAMPLE = {
    "type": "trace",
    "event": {
        "event": "action_exec",
        "tick": 1,
        "action": {
            "action": "click",
            "at": {"x": 0.5, "y": 0.5},
            "button": "left",
            "count": 1,
        },
        "target": "Parity test button",
        "took_ms": 1,
    },
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--interval", type=int, default=500, help="ms between lines")
    parser.add_argument("--count", type=int, default=5, help="lines to send")
    parser.add_argument("--timeout", type=float, default=10.0, help="connect seconds")
    args = parser.parse_args()

    runtime_dir = os.environ.get("XDG_RUNTIME_DIR")
    if not runtime_dir:
        print("XDG_RUNTIME_DIR is not set", file=sys.stderr)
        return 2
    path = os.path.join(runtime_dir, "hello-computer.sock")

    listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        os.unlink(path)
    except FileNotFoundError:
        pass
    listener.bind(path)
    os.chmod(path, 0o600)
    listener.listen(1)
    listener.settimeout(args.timeout)

    try:
        connection, _ = listener.accept()
    except socket.timeout:
        print("the extension never connected", file=sys.stderr)
        return 3
    finally:
        listener.close()

    line = (json.dumps(SAMPLE) + "\n").encode()
    for index in range(args.count):
        connection.sendall(line)
        if index + 1 < args.count:
            time.sleep(args.interval / 1000.0)
    # Keep the connection open a moment so a capture can race the fade-out.
    time.sleep(0.5)
    connection.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
