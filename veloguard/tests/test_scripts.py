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

from tests.programs import program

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
        for must in ("install-tree.sh", "build.sh"):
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


class VeloguardAgent(unittest.TestCase):
    """`veloguard-agent setup` and `veloguard-agent test <plugin>` reach the
    guard CLI (they used to `exec vg`, a function, and die with 127)."""

    def run_agent(self, *args: str) -> subprocess.CompletedProcess:
        with tempfile.TemporaryDirectory() as d:
            bindir = Path(d) / "bin"
            bindir.mkdir()
            fake = bindir / "veloguard"
            fake.write_text('#!/bin/sh\n[ "$*" = "agents tsv" ] && exec printf "hermes\\tHermes\\t1\\t0\\t\\t\\n"\necho "veloguard $*"\n')
            fake.chmod(0o755)
            env = {**os.environ, "HOME": d, "VELOGUARD_HOME": str(REPO / "veloguard"),
                   "PATH": f"{bindir}:{os.environ.get('PATH', '/usr/bin:/bin')}"}
            env.pop("WAYLAND_DISPLAY", None)
            env.pop("DISPLAY", None)
            return subprocess.run([program("veloguard-agent"), *args],
                                  capture_output=True, text=True, env=env, timeout=60, check=False)

    def test_setup(self):
        r = self.run_agent("setup")
        self.assertEqual((r.returncode, r.stdout.strip()), (0, "veloguard setup"), r.stderr)

    def test_test_a_plugin(self):
        r = self.run_agent("test", "hermes")
        self.assertEqual((r.returncode, r.stdout.strip()), (0, "veloguard agents test hermes"), r.stderr)


class SpeedtestLauncher(unittest.TestCase):
    """`speedtest` (veloguard-speedtest) runs only Ookla's pinned
    build: a planted or swapped binary is refused, a download that doesn't
    match the pin is never installed. (The network is a stub: curl writes
    junk, or fails.) Its pins are checked in the tool's own tests."""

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
        return subprocess.run([program("veloguard-speedtest"), *args], capture_output=True, text=True,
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


class LauncherTheme(unittest.TestCase):
    """Albert passes over theme files that are links: veloguard-theme keeps a
    real copy of the chosen theme's colours where it looks."""

    def test_the_copy_follows_the_theme(self):
        d = Path(tempfile.mkdtemp(prefix="vg-theme-"))
        self.addCleanup(shutil.rmtree, d, True)
        ini, log, stubs = d / ".local/share/albert/widgetsboxmodel/themes/VeloGuard.ini", d / "log", d / "bin"
        ini.parent.mkdir(parents=True)
        ini.symlink_to("../../../../../.config/veloguard/current/albert.ini")   # what older releases left
        stubs.mkdir()
        for name, body in (("albert", f'echo "$@" >> {log}'), ("pgrep", ""), ("pkill", ""), ("notify-send", "")):
            (stubs / name).write_text(f"#!/bin/sh\n{body}\n")
            (stubs / name).chmod(0o755)
        (stubs / "veloguard-theme-colors").symlink_to(program("veloguard-theme-colors"))

        def theme(*args: str) -> str:
            env = {"HOME": str(d), "PATH": f"{stubs}:/usr/bin:/bin", "VELOGUARD_THEMES_DIR": str(REPO / "desktop/themes")}
            subprocess.run([program("veloguard-theme"), *args], env=env, check=True, capture_output=True, timeout=30)
            self.assertFalse(ini.is_symlink())
            return ini.read_text()

        self.assertEqual(theme("ensure"), (REPO / "desktop/themes/aurora/albert.ini").read_text())
        self.assertFalse(log.exists())
        made = theme("set", "tokyo-night")      # a theme without colours of its own for Albert
        for line in ("window=#16161e", "highlight=#7aa2f7", "window_background_brush=#e016161e"):
            self.assertIn(line + "\n", made)
        theme("set", "tokyo-night")
        self.assertEqual(log.read_text(), "restart\n")      # it reads its theme once; nothing new, no restart


@unittest.skipUnless(os.geteuid() == 0, "needs root")
class BrotherPrinterSetup(unittest.TestCase):
    """brother-dcpt530dw-setup (the DCP-T530DW's plug-and-print): a queue with
    Brother's PPD for a DCP-T530DW CUPS sees on USB, once, and nothing for any
    other printer. CUPS's tools are stubs that log what they were asked."""

    def setUp(self):
        self.d = Path(tempfile.mkdtemp(prefix="vg-brother-"))
        self.addCleanup(shutil.rmtree, self.d, True)
        self.bin = self.d / "bin"
        self.bin.mkdir()
        self.log = self.d / "calls"
        self.ppd = self.d / "brother.ppd"
        self.ppd.write_text("*PPD-Adobe: \"4.3\"\n")

    def stub(self, name: str, body: str = ""):
        f = self.bin / name
        f.write_text(f'#!/bin/bash\necho "{name} $*" >> {self.log}\n{body}\n')
        f.chmod(0o755)

    def run_setup(self, usb: str, queues: str = "", default: str = "", taken: str = "") -> list[str]:
        self.stub("systemctl")
        self.stub("logger")
        self.stub("lpinfo", f"printf '%b\\n' {usb!r}")
        self.stub("lpstat", f'case "$1" in -r) exit 0;; -v) printf "%b" {queues!r};; '
                            f'-d) echo {default!r};; -p) [ "$2" = {taken!r} ];; esac')
        self.stub("lpadmin")
        env = {"PATH": f"{self.bin}:/usr/bin:/bin", "BROTHER_DCPT530DW_PPD": str(self.ppd)}
        r = subprocess.run([program("brother-dcpt530dw-setup")], capture_output=True, text=True, env=env,
                           timeout=60, check=False)
        self.assertEqual(r.returncode, 0, r.stderr)
        return [ln for ln in self.log.read_text().splitlines() if ln.startswith("lpadmin")]

    def test_a_new_dcp_t530dw_gets_a_queue_with_brothers_driver(self):
        uri = "usb://Brother/DCP-T530DW?serial=E80000001"
        calls = self.run_setup(f"direct {uri}", default="no system default destination")
        self.assertEqual(len(calls), 2, calls)
        add = calls[0].split()
        for want in ("-p", "Brother_DCP-T530DW", "-E", "-v", uri, "-P", str(self.ppd),
                     "printer-is-shared=false"):
            self.assertIn(want, add)
        self.assertTrue(any(w.startswith("PageSize=") for w in add))
        self.assertEqual(calls[1], "lpadmin -d Brother_DCP-T530DW")      # no default yet → this one

    def test_one_already_set_up_is_left_alone(self):
        uri = "usb://Brother/DCP-T530DW?serial=E80000001"
        calls = self.run_setup(f"direct {uri}", queues=f"device for Brother_DCP-T530DW: {uri}\n",
                               default="system default destination: Brother_DCP-T530DW")
        self.assertEqual(calls, [])

    def test_a_second_one_gets_its_own_queue(self):
        # the first one's URI begins with the second's
        first = "usb://Brother/DCP-T530DW?serial=E800000012"
        second = "usb://Brother/DCP-T530DW?serial=E80000001"
        calls = self.run_setup(f"direct {first}\ndirect {second}", queues=f"device for Brother_DCP-T530DW: {first}\n",
                               default="system default destination: Brother_DCP-T530DW", taken="Brother_DCP-T530DW")
        self.assertEqual(len(calls), 1, calls)
        self.assertIn(f"-p Brother_DCP-T530DW_2 -E -v {second} ", calls[0])

    def test_other_printers_are_not_its_business(self):
        calls = self.run_setup("direct usb://Brother/HL-L2350DW%20series?serial=X1",
                               default="no system default destination")
        self.assertEqual(calls, [])



class TvWifi(unittest.TestCase):
    """The TV launcher's Wi-Fi helper, against a stand-in nmcli."""

    NMCLI = r"""#!/bin/bash
printf '%s\n' "$*" >> "$VG_LOG"
case "$*" in
  *"connection show"*) cat "$VG_KNOWN" 2>/dev/null ;;
  "connection delete id "*) : > "$VG_KNOWN" ;;
  "connection up id "*|"connection up uuid "*) [ "${VG_UP:-ok}" = ok ] || { echo "Error: Connection activation failed: $VG_UP" >&2; exit 4; } ;;
  *"--ask device wifi connect"*)
    printf 'Password: '; IFS= read -r pw; echo "Living Room" > "$VG_KNOWN"
    if [ -n "${VG_FAIL:-}" ]; then echo "Error: $VG_FAIL"; exit 10; fi
    [ "$pw" = correct-horse ] && { echo "Device 'wlan0' successfully activated."; exit 0; }
    echo "Passwords or encryption keys are required to access the wireless network 'Living Room'."
    IFS= read -r again; sleep 60 ;;
esac
"""

    def setUp(self):
        self.d = Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, self.d, True)
        (self.d / "nmcli").write_text(self.NMCLI); (self.d / "nmcli").chmod(0o755)
        self.known = self.d / "known"; self.known.write_text("")
        self.log = self.d / "log"; self.log.write_text("")

    def go(self, *args, password=None, **env):
        e = {**os.environ, "PATH": f"{self.d}:{os.environ['PATH']}", "VG_LOG": str(self.log),
             "VG_KNOWN": str(self.known), "XDG_RUNTIME_DIR": str(self.d), **env}
        r = subprocess.run([program("veloguard-tv-wifi"), *args], input=(password + "\n") if password else "",
                           capture_output=True, text=True, env=e, timeout=20)
        return r.returncode, r.stdout.strip()

    def test_a_new_network_asks_for_its_password(self):
        self.assertEqual(self.go("up", "Living Room")[0], 10)
        self.known.write_text("Living Room\n")
        self.assertEqual(self.go("up", "Living Room")[0], 0)
        rc, out = self.go("up", "Living Room", VG_UP="Secrets were required, but not provided.")
        self.assertEqual((rc, out), (10, "Wrong password"))

    def test_joining_never_puts_the_password_on_a_command_line(self):
        self.assertEqual(self.go("join", "Living Room", password="correct-horse"), (0, ""))
        self.assertIn("device wifi connect Living Room", self.log.read_text())
        self.assertNotIn("correct-horse", self.log.read_text())
        self.assertEqual(self.known.read_text(), "Living Room\n")

    def test_a_refused_password_says_so_at_once_and_leaves_no_profile(self):
        self.assertEqual(self.go("join", "Living Room", password="wrong-pass"), (1, "Wrong password"))
        self.assertEqual(self.known.read_text(), "")

    def test_other_failures_are_not_called_a_wrong_password(self):
        rc, out = self.go("join", "Living Room", password="correct-horse", VG_FAIL="No network with SSID 'Living Room' found.")
        self.assertEqual((rc, out), (1, "That network is out of range now"))

    def test_the_bars_menu_keeps_the_password_off_the_command_line_too(self):
        said = self.d / "said"
        for name, body in {
            "nmcli": self.NMCLI.replace('case "$*" in', """case "$*" in
  "-t radio wifi") echo enabled ;;
  *IN-USE*) echo ":80:WPA2:Living Room" ;;"""),
            "veloguard-dmenu": """#!/bin/bash
printf '%s\n' "$*" >> "$VG_LOG"
case "$*" in *--password*) echo "$VG_TYPED" ;; *) head -1 ;; esac
""",
            "notify-send": f"""#!/bin/bash
printf '%s\n' "${{@: -1}}" >> {said}
""",
        }.items():
            (self.d / name).write_text(body); (self.d / name).chmod(0o755)
        (self.d / "veloguard-tv-wifi").symlink_to(program("veloguard-tv-wifi"))
        for typed, want in (("correct-horse", "Connected to Living Room"),
                            ("wrong-pass", "Couldn't connect to Living Room: Wrong password")):
            said.write_text(""); self.known.write_text("")
            e = {**os.environ, "PATH": f"{self.d}:{os.environ['PATH']}", "VG_LOG": str(self.log), "VG_KNOWN": str(self.known),
                 "VG_TYPED": typed, "XDG_RUNTIME_DIR": str(self.d)}
            subprocess.run([program("veloguard-wifi-menu")], env=e, timeout=30, check=True, capture_output=True)
            self.assertIn(want, said.read_text())
            self.assertIn("device wifi connect Living Room", self.log.read_text())
            self.assertNotIn(typed, self.log.read_text())

    def test_the_bars_button_opens_the_panels_page_and_the_list_is_the_fallback(self):
        nmcli = self.NMCLI.replace('case "$*" in', """case "$*" in
  "-t radio wifi") echo enabled ;;
  *IN-USE*) echo ":80:WPA2:Living Room" ;;""")
        stubs = {"nmcli": nmcli,
                 "qs": '#!/bin/bash\necho "qs $*" >> "$VG_LOG"\necho "$VG_SHOWN"\n',
                 "veloguard-dmenu": '#!/bin/bash\necho "menu $*" >> "$VG_LOG"\nexit 1\n'}
        for name, body in stubs.items():
            (self.d / name).write_text(body); (self.d / name).chmod(0o755)
        for shown in ("true", "false"):
            self.log.write_text("")
            e = {**os.environ, "PATH": f"{self.d}:{os.environ['PATH']}", "VG_LOG": str(self.log), "VG_SHOWN": shown}
            subprocess.run([program("veloguard-wifi-menu")], env=e, timeout=30, check=True, capture_output=True)
            log = self.log.read_text()
            self.assertIn("qs -c veloguard ipc call panel wifi\n", log)
            self.assertEqual("menu -p Wi-Fi networks" in log, shown == "false", log)

    def test_a_saved_profile_is_connected_by_its_uuid(self):
        self.assertEqual(self.go("up", "Living Room", "0f5c-AB12")[0], 0)      # whatever its profile is called
        self.assertEqual(self.log.read_text(), "connection up uuid 0f5c-AB12\n")
        self.assertEqual(self.go("up", "Living Room", "x; reboot")[0], 2)


if __name__ == "__main__":
    unittest.main()