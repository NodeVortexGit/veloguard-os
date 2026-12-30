"""VeloGuard's compiled programs for the tests: exactly what a release ships
(rust/prebuilt), unpacked once, under the names an installed system has."""
from __future__ import annotations

import atexit
import platform
import shutil
import subprocess
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
ARCHIVE = REPO / "rust" / "prebuilt" / f"{platform.machine()}.tar.zst"
_dir: Path | None = None


def program(name: str) -> str:
    global _dir
    if _dir is None:
        _dir = Path(tempfile.mkdtemp(prefix="vg-programs-"))
        atexit.register(shutil.rmtree, _dir, True)
        subprocess.run(["tar", "--zstd", "-xf", str(ARCHIVE), "-C", str(_dir)], check=True)
    p = _dir / name
    if not p.exists():          # a small tool: a link to veloguard-tools
        p.symlink_to("veloguard-tools")
    return str(p)
