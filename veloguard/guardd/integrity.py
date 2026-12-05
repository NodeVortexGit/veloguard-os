"""Integrity — the guard checks itself (zero trust: assume breach).

A root-only baseline (/var/lib/veloguard/integrity.json) holds the sha256 of
every file that IS the guard: its code, its helpers on PATH, the agents'
plugins, its polkit rules, firewall, Codex policy and units. `check` (at boot
and every 6 h, veloguard-integrity.timer) compares; anything changed, added or
gone outside a deploy becomes an incident ("Investigate with an AI agent").

`update` re-seals everything as it is now: the person's call, from a terminal
(agents are denied it — it would blind this check). A VeloGuard update calls
`reseal` instead: only what the update explains — a file that is now exactly
what the deployed release put there, or one the release took away — takes its
new state; every other difference keeps the old expectation and stays a
finding (guardd/updater.py).
"""
from __future__ import annotations

import glob
import hashlib
import json
import os
import subprocess
import tempfile
import time
from collections.abc import Callable
from pathlib import Path

BASELINE = Path("/var/lib/veloguard/integrity.json")
COVERED = [
    "/opt/veloguard/guardd/*.py", "/opt/veloguard/bin/*", "/opt/veloguard/provision/*",
    "/opt/veloguard/*.json", "/usr/local/bin/veloguard*", "/usr/share/veloguard/agents/**",
    "/etc/veloguard/**", "/etc/polkit-1/rules.d/49-veloguard*", "/etc/codex/requirements.toml",
    "/etc/systemd/system/veloguard*", "/etc/tmpfiles.d/veloguard.conf",
    "/etc/sysctl.d/90-veloguard*", "/etc/systemd/resolved.conf.d/90-veloguard*",
    "/etc/NetworkManager/conf.d/90-veloguard*", "/etc/NetworkManager/dispatcher.d/90-veloguard",
]
SKIP = ("/__pycache__/", ".orig-", ".pyc")
# the compiled check (rust/src/integrity.rs) — it sees hidden files too
RUST = Path(__file__).resolve().parent.parent / "bin" / "veloguard-integrity"


def rust_helper() -> Path | None:
    """The compiled check, when it's installed the way the guard trusts a
    helper: root-owned, nobody else can write it."""
    try:
        st = RUST.stat()
    except OSError:
        return None
    if st.st_uid == 0 and not st.st_mode & 0o022 and os.access(RUST, os.X_OK):
        return RUST
    return None


def files() -> list[str]:
    out = set()
    for pat in COVERED:
        for f in glob.glob(pat, recursive=True):
            if os.path.isfile(f) and not any(s in f for s in SKIP):
                out.add(os.path.realpath(f) if not os.path.islink(f) else f)
    return sorted(out)


def digest(path: str) -> str:
    if os.path.islink(path):
        return "link:" + os.readlink(path)
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 16), b""):
            h.update(chunk)
    return h.hexdigest()


def snapshot() -> dict[str, str]:
    snap = {}
    for f in files():
        try:
            snap[f] = digest(f)
        except OSError:
            continue
    return snap


def _write(snap: dict[str, str]) -> None:
    BASELINE.parent.mkdir(parents=True, exist_ok=True)
    tmp = BASELINE.with_suffix(".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump({"ts": time.time(), "files": snap}, f, indent=1)
    os.replace(tmp, BASELINE)


def update() -> int:
    snap = snapshot()
    _write(snap)
    return len(snap)


def baseline() -> dict[str, str] | None:
    try:
        files = json.loads(BASELINE.read_text())["files"]
    except (OSError, ValueError, KeyError, TypeError):
        return None
    return dict(files) if isinstance(files, dict) else None


def current() -> dict[str, str]:
    """The guard's files now, as the check that runs here sees them: the Rust
    check's view when it's the one installed (asked for a first baseline into a
    scratch file — no audit entry, the real baseline untouched)."""
    rs = rust_helper()
    if rs:
        with tempfile.TemporaryDirectory(prefix="vg-integrity-") as d:
            out = Path(d) / "now.json"
            r = subprocess.run([str(rs), "check"], capture_output=True, text=True, timeout=900,
                               check=False, env={**os.environ, "VELOGUARD_BASELINE": str(out)})
            try:
                if r.returncode == 0:
                    return dict(json.loads(out.read_text())["files"])
            except (OSError, ValueError, KeyError, TypeError):
                pass
    return snapshot()


def reseal(explained: Callable[[str, str | None], bool],
           restore: dict[str, str | None] | None = None) -> dict | None:
    """Re-baseline what `explained(path, digest_now_or_None)` vouches for. A
    path in `restore` (a rollback's) goes back to the expectation it had then
    (None: not expected) unless explained; every other difference keeps the
    old baseline's entry — still a finding at the next check. Returns
    {"sealed", "still"}; None (nothing written) without a baseline yet — the
    first check takes one."""
    old = baseline()
    if old is None:
        return None
    now = current()
    restore = restore or {}
    new: dict[str, str] = {}
    sealed: list[str] = []
    still: list[str] = []
    changed = False
    for f in sorted(set(old) | set(now) | set(restore)):
        was, cur = old.get(f), now.get(f)
        if (was == cur and f not in restore) or explained(f, cur):
            want = cur
        elif f in restore:
            want = restore[f]
        else:
            want = was
        if want is not None:
            new[f] = want
        changed |= want != was
        if want != cur:
            still.append(f)
        elif want != was:
            sealed.append(f)
    if changed:
        _write(new)
    return {"sealed": sealed, "still": still}


def check() -> dict:
    """{"changed", "added", "removed"} against the baseline (or "no_baseline")."""
    try:
        base = json.loads(BASELINE.read_text())["files"]
    except (OSError, ValueError, KeyError):
        return {"no_baseline": True}
    now = snapshot()
    return {"changed": sorted(f for f in now if f in base and now[f] != base[f]),
            "added": sorted(f for f in now if f not in base),
            "removed": sorted(f for f in base if f not in now)}
