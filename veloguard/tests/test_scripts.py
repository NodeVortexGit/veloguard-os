"""The repository's shell scripts: they parse, and none `exec`s one of its own
shell functions (bash's exec only starts programs — `exec vg …` with vg() a
function dies with "exec: vg: not found"). stdlib unittest, no root needed.

    cd veloguard && python3 -m unittest tests.test_scripts -v
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SKIP_DIRS = {".git", "target", "node_modules", "work", "__pycache__", "out"}

FUNC_DEF = re.compile(r"^\s*(?:function\s+([A-Za-z_][\w-]*)|([A-Za-z_][\w-]*)\s*\(\s*\))", re.MULTILINE)
# `exec` where a command starts: line start, after ; & | ( ) { or a keyword.
EXEC_AT = re.compile(r"(?:^|[;&|(){!]|\b(?:then|else|do|elif)\b)\s*exec\b((?:[ \t]+[^\s;&|)]+)*)")


def shell_scripts() -> list[Path]:
    out = []
    for root, dirs, names in os.walk(REPO):
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
        for n in names:
            p = Path(root) / n
            if p.is_symlink() or not p.is_file():
                continue
            try:
                with open(p, "rb") as f:
                    first = f.readline(200)
            except OSError:
                continue
            if n.endswith(".sh") or (first.startswith(b"#!") and re.search(rb"\b(bash|sh)\b", first)):
                out.append(p)
    return sorted(out)


def exec_targets(src: str) -> list[tuple[int, str]]:
    """(line, program) for every `exec PROGRAM …` (redirection-only execs and
    exec's own options skipped)."""
    found = []
    for lineno, line in enumerate(src.splitlines(), 1):
        code = re.sub(r"(^|\s)#.*$", r"\1", line)          # drop a trailing comment
        for m in EXEC_AT.finditer(code):
            words = m.group(1).split()
            i = 0
            while i < len(words) and words[i].startswith("-"):
                i += 2 if words[i] == "-a" else 1
            while i < len(words) and re.match(r"^\d*[<>]", words[i]):   # exec 3>&1, exec >log
                i += 1
            if i < len(words):
                found.append((lineno, words[i].strip("\"'")))
    return found


class ShellScripts(unittest.TestCase):
    def test_found_the_scripts(self):
        names = {p.name for p in shell_scripts()}
        for must in ("veloguard-agent", "veloguard-update", "install-tree.sh", "build.sh"):
            self.assertIn(must, names)

    def test_they_parse(self):
        bad = []
        for p in shell_scripts():
            r = subprocess.run(["bash", "-n", str(p)], capture_output=True, text=True, check=False)
            if r.returncode:
                bad.append(f"{p.relative_to(REPO)}: {r.stderr.strip()}")
        self.assertEqual(bad, [])

    def test_no_script_execs_its_own_function(self):
        bad = []
        for p in shell_scripts():
            src = p.read_text(errors="replace")
            funcs = {a or b for a, b in FUNC_DEF.findall(src)}
            for line, prog in exec_targets(src):
                if prog in funcs:
                    bad.append(f"{p.relative_to(REPO)}:{line}: exec {prog} — {prog} is a shell function")
        self.assertEqual(bad, [])

    def test_the_scanner_catches_it(self):
        src = 'vg() { command veloguard "$@"; }\ncase $1 in\n  setup)  exec vg setup ;;\nesac\n' \
              'if x; then exec vg agents test "$b"; fi\nexec 3>&1\nexec -a name veloguard\n'
        self.assertEqual(exec_targets(src), [(3, "vg"), (5, "vg"), (7, "veloguard")])


@unittest.skipIf(shutil.which("bash") is None or shutil.which("python3") is None, "needs bash")
class VeloguardAgent(unittest.TestCase):
    """`veloguard-agent setup` and `veloguard-agent test <plugin>` reach the
    guard CLI (they used to `exec vg`, a function, and die with 127)."""

    def run_agent(self, *args: str) -> subprocess.CompletedProcess:
        with tempfile.TemporaryDirectory() as d:
            bindir = Path(d) / "bin"
            bindir.mkdir()
            fake = bindir / "veloguard"
            fake.write_text('#!/bin/sh\necho "veloguard $*"\n')
            fake.chmod(0o755)
            env = {**os.environ, "HOME": d, "VELOGUARD_HOME": str(REPO / "veloguard"),
                   "PATH": f"{bindir}:{os.environ.get('PATH', '/usr/bin:/bin')}"}
            env.pop("WAYLAND_DISPLAY", None)
            env.pop("DISPLAY", None)
            return subprocess.run(["bash", str(REPO / "desktop/bin/veloguard-agent"), *args],
                                  capture_output=True, text=True, env=env, timeout=60, check=False)

    def test_setup(self):
        r = self.run_agent("setup")
        self.assertEqual((r.returncode, r.stdout.strip()), (0, "veloguard setup"), r.stderr)

    def test_test_a_plugin(self):
        r = self.run_agent("test", "hermes")
        self.assertEqual((r.returncode, r.stdout.strip()), (0, "veloguard agents test hermes"), r.stderr)


if __name__ == "__main__":
    unittest.main()
