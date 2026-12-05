#!/usr/bin/env python3
"""Talk to the guest through the QEMU guest agent (boot.sh's qga.sock).

  qga.py sh 'COMMAND'        run COMMAND in the guest as root (guest-exec);
                             prints its stdout/stderr, exits with its status
  qga.py wait [SECONDS]      wait until the agent answers (default 900 s)
  qga.py CMD [ARGS-JSON]     any agent command, e.g. guest-ping, guest-info,
                             guest-shutdown; prints the raw answer

QGA_TIMEOUT (seconds, default 300) bounds a `sh` command.
(c) VeloGuardOS — IVELINYTBG1
"""
import base64
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from vmio import Json

SYNC_ID = 4242


def connect(timeout: float = 30) -> Json:
    c = Json("qga.sock", timeout)
    # The agent answers stale replies from an earlier client first;
    # guest-sync with an id of ours lines the stream up again.
    c.send("guest-sync", {"id": SYNC_ID})
    while c.read().get("return") != SYNC_ID:
        pass
    return c


def sh(command: str) -> int:
    c = connect()
    c.send("guest-exec", {"path": "/bin/sh", "arg": ["-c", command], "capture-output": True})
    pid = c.reply()["return"]["pid"]
    end = time.monotonic() + float(os.environ.get("QGA_TIMEOUT", "300"))
    while time.monotonic() < end:
        c.send("guest-exec-status", {"pid": pid})
        st = c.reply()["return"]
        if st.get("exited"):
            sys.stdout.write(base64.b64decode(st.get("out-data", "")).decode("utf-8", "replace"))
            sys.stderr.write(base64.b64decode(st.get("err-data", "")).decode("utf-8", "replace"))
            return st.get("exitcode", 0)
        time.sleep(0.5)
    print("qga.py: the command did not finish within QGA_TIMEOUT", file=sys.stderr)
    return 124


def wait(seconds: float) -> int:
    start = time.monotonic()
    while time.monotonic() - start < seconds:
        try:
            c = connect(timeout=8)
            c.send("guest-ping")
            if "return" in c.reply():
                print(f"the guest agent answered after {time.monotonic() - start:.0f} s")
                return 0
        except (OSError, ValueError):
            pass
        time.sleep(10)
    print(f"qga.py: no answer from the guest agent in {seconds:.0f} s", file=sys.stderr)
    return 1


def main(argv) -> int:
    if not argv:
        print(__doc__, file=sys.stderr)
        return 2
    if argv[0] == "sh" and len(argv) == 2:
        return sh(argv[1])
    if argv[0] == "wait":
        return wait(float(argv[1]) if len(argv) > 1 else 900)
    c = connect()
    c.send(argv[0], json.loads(argv[1]) if len(argv) > 1 else None)
    if argv[0] in ("guest-shutdown",):      # answers nothing: the guest goes away
        return 0
    print(json.dumps(c.reply()))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
