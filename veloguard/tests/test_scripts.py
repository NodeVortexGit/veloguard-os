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


@unittest.skipIf(shutil.which("bash") is None or shutil.which("sha256sum") is None, "needs bash + coreutils")
class SpeedtestLauncher(unittest.TestCase):
    """`speedtest` (veloguard/bin/veloguard-speedtest) runs only Ookla's pinned
    build: a planted or swapped binary is refused, a download that doesn't
    match the pin is never installed. (The network is a stub: curl writes
    junk, or fails.)"""

    SCRIPT = REPO / "veloguard/bin/veloguard-speedtest"

    def setUp(self):
        self.d = Path(tempfile.mkdtemp(prefix="vg-speedtest-"))
        self.addCleanup(shutil.rmtree, self.d, True)
        self.sys, self.data, self.bin = self.d / "sys", self.d / "data", self.d / "bin"
        self.bin.mkdir()
        self.ran = self.d / "planted-ran"

    def plant(self, where: Path):
        where.mkdir(parents=True, exist_ok=True)
        f = where / "speedtest"
        f.write_text(f"#!/bin/sh\ntouch {self.ran}\n")
        f.chmod(0o755)

    def curl(self, body: str):
        c = self.bin / "curl"
        c.write_text("#!/bin/bash\n" + body + "\n")
        c.chmod(0o755)

    def run_it(self, *args: str) -> subprocess.CompletedProcess:
        env = {"PATH": f"{self.bin}:/usr/bin:/bin", "HOME": str(self.d), "XDG_DATA_HOME": str(self.data),
               "VELOGUARD_SPEEDTEST_SYS_DIR": str(self.sys)}
        return subprocess.run(["bash", str(self.SCRIPT), *args], capture_output=True, text=True,
                              env=env, timeout=60, check=False)

    def test_a_planted_binary_is_never_run(self):
        self.plant(self.sys)
        self.plant(self.data / "veloguard/speedtest")
        self.curl("exit 7")                                     # offline
        r = self.run_it("--version")
        self.assertNotEqual(r.returncode, 0)
        self.assertFalse(self.ran.exists(), "a binary that isn't Ookla's pinned build ran")
        self.assertIn("isn't the pinned build", r.stderr)

    def test_a_download_off_the_pin_is_not_installed(self):
        # curl "succeeds" with something that isn't Ookla's tarball
        self.curl('while [ $# -gt 0 ]; do [ "$1" = -o ] && { echo junk > "$2"; shift; }; shift; done; exit 0')
        r = self.run_it("--veloguard-fetch")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("doesn't match the pinned checksum", r.stderr)
        self.assertFalse((self.data / "veloguard/speedtest/speedtest").exists())

    def test_the_pins_are_whole(self):
        src = self.SCRIPT.read_text()
        pins = re.findall(r"^\s*(TGZ_SHA|BIN_SHA)=(\S*)", src, re.MULTILINE)
        self.assertEqual(len(pins), 4)                          # tarball + binary, x86_64 + aarch64
        for name, value in pins:
            self.assertRegex(value, r"^[0-9a-f]{64}$", name)
        self.assertNotIn("--accept-license", src)               # Ookla's licence is the user's to accept


if __name__ == "__main__":
    unittest.main()
