"""Things that drifted on a running install (found by the owner's guard agent
auditing a 0.1.0 machine): notifications that wait forever, a wake phrase that
silently stops being the one in use, agent plugins left at an old copy, a
config merge nobody is reminded of, an API error that doesn't say which model,
and a config file that lists only half its choices. stdlib unittest, no root.

    cd veloguard && python3 -m unittest tests.test_upkeep -v
"""

from __future__ import annotations

import json
import os
import re
import shutil
import signal
import socketserver
import subprocess
import tempfile
import threading
import time
import unittest
from pathlib import Path

from tests.programs import program

HERE = Path(__file__).resolve().parent

class ActionNotificationsExpire(unittest.TestCase):
    """A notification with actions is a consent surface, like the Approve /
    Deny dialog: it gets the same lifetime (no answer = nothing is done) —
    not a notify-send process waiting forever in the guard's cgroup."""

    def test_veloguard_notify_waits_no_longer_either(self):
        # the incident balloon (critical: most notification daemons keep
        # those, whatever -t says) is bounded by the same 2 minutes
        with tempfile.TemporaryDirectory() as tmp:
            d = Path(tmp)
            log = d / "calls.log"
            log.touch()
            stands = {"notify-send": 'echo "notify-send $*" >> "$LOG"\ncase "$*" in *--wait*) echo 41; exec sleep 60 ;; esac',
                      # the real time limit, only shorter
                      "timeout": 'echo "limit $1" >> "$LOG"; shift; exec /usr/bin/timeout 1 "$@"'}
            for name, body in stands.items():
                (d / name).write_text(f"#!/bin/sh\n{body}\n")
                (d / name).chmod(0o755)
            env = {"PATH": f"{d}:/usr/bin:/bin", "LOG": str(log)}
            subprocess.run([program("veloguard-notify"), "--incident", "7", "Caught", "a thing"], env=env, timeout=10, check=True)
            end = time.time() + 20
            while " -r 41 " not in log.read_text() and time.time() < end:
                time.sleep(0.05)
            calls = log.read_text()
        self.assertIn("limit 120\n", calls)
        self.assertIn("-t 120000 --wait", calls)
        self.assertIn("-r 41 Caught a thing — no answer in 2 minutes", calls)    # left as a plain note


REPO = HERE.parents[1]
FAKE_HERMES = """#!/bin/sh
echo "$*" >> "$FAKE_LOG"
case "$1 $2" in
  "plugins list") echo "veloguard  enabled"; echo "veloguard-guard  enabled" ;;
  "mcp list") echo "veloguard" ;;
esac
exit 0
"""


class AgentPluginsFollowUpdates(unittest.TestCase):
    """Agents get a copy of the plugin (skill, MCP tools, the check) when
    they're connected; an update ships a new one. The agents that were
    connected get it again after the update — and only those, only then."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        d = Path(self.tmp.name)
        os.chmod(d, 0o755)
        self.share, self.home, self.bin = d / "share", d / "home", d / "bin"
        skill = self.share / "agent-plugin/veloguard/skills/veloguard-guard"
        skill.mkdir(parents=True)
        (skill / "SKILL.md").write_text("v2: sudo_run, process_list, journal\n")
        (self.share / "agent-plugin/veloguard/hooks").mkdir()
        (self.share / "agent-plugin/veloguard/hooks/guard_hook.py").write_text("# hook\n")
        (self.share / "hermes-plugin/veloguard-guard").mkdir(parents=True)
        (self.share / "hermes-plugin/veloguard-guard/plugin.yaml").write_text("name: veloguard-guard\n")
        # connected on an earlier release, before there was a list: a stale copy
        old = self.home / ".hermes/plugins/veloguard/skills/veloguard-guard"
        old.mkdir(parents=True)
        (old / "SKILL.md").write_text("v1: nine tools\n")
        self.bin.mkdir()
        for name in ("hermes", "kimi"):                   # kimi: installed, never connected
            (self.bin / name).write_text(FAKE_HERMES)
            (self.bin / name).chmod(0o755)
        self.log = d / "calls.log"
        self.log.touch()
        # its own copy: the tests' shared folder is closed to the user it runs as
        self.program = shutil.copy(program("veloguard-agent-connect"), d / "veloguard-agent-connect")
        if os.geteuid() == 0:                             # the script won't run as root
            for p in [d, *d.rglob("*")]:
                os.chown(p, 65534, 65534)

    def connect(self, *args, ok=True, **extra):
        env = {"PATH": f"{self.bin}:/usr/bin:/bin", "HOME": str(self.home), "FAKE_LOG": str(self.log),
               "VELOGUARD_AGENTS_SHARE": str(self.share), "LC_ALL": "C", **extra}
        pre = ["setpriv", "--reuid=65534", "--regid=65534", "--clear-groups", "--"] if os.geteuid() == 0 else []
        r = subprocess.run([*pre, str(self.program), *args], env=env, capture_output=True, text=True,
                           timeout=60, check=False)
        if ok:
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r

    def hang(self, name):
        """An agent CLI that never answers (what blocked a bare connect for over a minute)."""
        (self.bin / name).write_text('#!/bin/sh\necho $$ >> "$FAKE_LOG.pids"\nexec sleep 300\n')
        (self.bin / name).chmod(0o755)
        if os.geteuid() == 0:
            os.chown(self.bin / name, 65534, 65534)

    def test_an_agent_that_hangs_holds_up_nothing_else(self):
        self.hang("codex")
        t0 = time.monotonic()
        r = self.connect("codex", "hermes", ok=False, VELOGUARD_CONNECT_TIMEOUT="2")
        took = time.monotonic() - t0
        self.assertLess(took, 20, r.stdout + r.stderr)
        self.assertEqual(r.returncode, 1)
        self.assertIn("codex: no answer", r.stderr)
        self.assertIn("hermes: VeloGuard plugin connected", r.stdout)
        self.assertEqual(list(self.connected()), ["hermes"])
        self.assertNothingLeftRunning()

    def assertNothingLeftRunning(self):
        # the hung CLI went with its timeout — no orphan left behind, waiting
        pids = [int(p) for p in Path(f"{self.log}.pids").read_text().split()]
        self.assertTrue(pids)
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and any(Path(f"/proc/{p}").exists() for p in pids):
            time.sleep(0.1)
        self.assertFalse([p for p in pids if Path(f"/proc/{p}").exists()])

    def test_the_first_refresh_looks_without_hanging_either(self):
        self.hang("claude")                                            # `claude plugin list` never ends
        t0 = time.monotonic()
        self.connect("--refresh", VELOGUARD_CONNECT_TIMEOUT="2")
        self.assertLess(time.monotonic() - t0, 20)
        self.assertEqual(list(self.connected()), ["hermes"])            # claude: couldn't tell, not listed
        self.assertNothingLeftRunning()

    def skill(self):
        return (self.home / ".hermes/plugins/veloguard/skills/veloguard-guard/SKILL.md").read_text()

    def test_an_update_refreshes_the_agents_that_were_connected(self):
        self.connect("--refresh")
        self.assertTrue(self.skill().startswith("v2"))                 # the stale copy replaced
        self.assertEqual(list(self.connected()), ["hermes"])
        self.assertRegex(self.connected()["hermes"], r"^[0-9a-f]{64}$")   # with what it now has
        self.assertFalse((self.home / ".kimi-code").exists())          # never connected: left alone
        self.log.write_text("")
        self.connect("--refresh")                                      # nothing new shipped
        self.assertEqual(self.log.read_text(), "")
        (self.share / "agent-plugin/veloguard/skills/veloguard-guard/SKILL.md").write_text("v3\n")
        self.connect("--refresh")                                      # the next update
        self.assertEqual(self.skill(), "v3\n")

    def connected(self):
        f = self.home / ".local/share/veloguard/agents-connected"
        return dict(l.split() for l in f.read_text().splitlines() if l.strip())

    def test_a_refresh_that_fails_is_tried_again(self):
        (self.bin / "hermes").write_text("#!/bin/sh\nexit 1\n")            # hermes breaks this time
        if os.geteuid() == 0:
            os.chown(self.bin / "hermes", 65534, 65534)
        env = {"PATH": f"{self.bin}:/usr/bin:/bin", "HOME": str(self.home), "FAKE_LOG": str(self.log),
               "VELOGUARD_AGENTS_SHARE": str(self.share)}
        pre = ["setpriv", "--reuid=65534", "--regid=65534", "--clear-groups", "--"] if os.geteuid() == 0 else []
        subprocess.run([*pre, str(self.program), "--refresh"], env=env, capture_output=True, timeout=60,
                       check=False)
        self.assertEqual(self.connected(), {"hermes": "-"})                 # still owed
        (self.bin / "hermes").write_text(FAKE_HERMES)                        # fixed
        self.connect("--refresh")
        self.assertRegex(self.connected()["hermes"], r"^[0-9a-f]{64}$")
        self.assertTrue(self.skill().startswith("v2"))

    def test_connecting_keeps_the_list(self):
        self.connect("hermes")
        self.assertEqual(list(self.connected()), ["hermes"])
        self.log.write_text("")
        self.connect("--refresh")                                      # already current
        self.assertEqual(self.log.read_text(), "")

    def test_connecting_one_agent_doesnt_make_the_others_current(self):
        f = self.home / ".local/share/veloguard/agents-connected"
        f.parent.mkdir(parents=True)
        f.write_text("hermes " + "0" * 64 + "\nkimi " + "0" * 64 + "\n")   # both, an older release
        if os.geteuid() == 0:
            for p in (f.parent.parent, f.parent, f):
                os.chown(p, 65534, 65534)
        self.connect("hermes")
        got = self.connected()
        self.assertNotEqual(got["hermes"], "0" * 64)
        self.assertEqual(got["kimi"], "0" * 64)                        # still owed its refresh
        self.connect("--refresh")
        self.assertEqual(self.connected()["kimi"], got["hermes"])
        self.assertTrue((self.home / ".kimi-code/skills/veloguard-guard/SKILL.md").is_file())

    def test_the_refresh_runs_at_login_and_after_a_deploy(self):
        unit = (REPO / "iso/airootfs/etc/systemd/user/veloguard-agent-refresh.service").read_text()
        self.assertIn("ExecStart=/usr/local/bin/veloguard-agent-connect --refresh", unit)
        self.assertIn("ConditionUser=!@system", unit)
        # never on the login path: a oneshot holds default.target until it's done
        self.assertNotIn("Type=oneshot", unit)
        self.assertIn("Type=exec", unit)
        self.assertIn("RuntimeMaxSec=", unit)
        link = REPO / "iso/airootfs/etc/systemd/user/default.target.wants/veloguard-agent-refresh.service"
        self.assertTrue(link.is_symlink())
        # ...and an update that brought the agents something new starts it for everyone signed in (that needs a
        # running system, so only that the updater names the unit can be checked here)
        self.assertIn('"veloguard-agent-refresh.service"', (REPO / "rust/src/updater.rs").read_text())


class ConfigSaysWhatRuns(unittest.TestCase):
    def test_every_brain_is_a_choice_and_state_wins(self):
        cfg = json.loads((REPO / "veloguard/config.json").read_text())
        plugins = sorted(p.stem for p in (REPO / "desktop/agents/plugins").glob("*.json"))
        self.assertTrue(plugins)
        for name in ["mock", "snn", "claude", "ollama", *plugins]:
            self.assertIn(name, cfg["_choices"], name)
        self.assertIn("state.json", cfg["_note"])                       # where the choice really lives
        self.assertEqual(cfg["adapter"], "mock")                        # the factory default, unchanged


class SessionStartWithoutJournal(unittest.TestCase):
    """veloguard-session-start starts the bar and the shell through
    systemd-cat (their output in the journal). Where the journal can't be
    reached (a container, a chroot, journald restarting) systemd-cat exits
    before running anything — and nothing of the desktop started. Then:
    straight, without the journal."""

    def test_no_journal_still_starts_the_program(self):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            fake = d / "systemd-cat"
            fake.write_text("#!/bin/sh\necho 'Failed to create stream fd' >&2\nexit 1\n")
            fake.chmod(0o755)
            env = {**os.environ, "PATH": f"{d}:{os.environ['PATH']}",
                   "VELOGUARD_JOURNAL_SOCKET": str(d / "no-journal")}
            r = subprocess.run([program("veloguard-session-start"), "sh", "-c",
                                f"echo ran > {d / 'ran'}"], env=env, capture_output=True, text=True,
                               timeout=30, check=False)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertTrue((d / "ran").exists())


class SessionStartOfABarNobodySees(unittest.TestCase):
    """GTK's layer-shell library takes a window back for good when the
    compositor doesn't answer within a second, as at a cold first login on a
    slow machine: the bar runs on without ever being on screen. It's started
    again then, and what it says still reaches the journal."""

    LOST = "(waybar:7): Gtk-WARNING **: 08:09:32.901: Timed out waiting for initial .configure"

    def start(self, d: Path, script: str, name: str = "waybar") -> tuple[subprocess.CompletedProcess, bytes]:
        bar = d / name
        bar.write_text(f"#!/bin/sh\necho start >> {d}/starts\n{script}\n")
        bar.chmod(0o755)
        heard: list[bytes] = []

        class Stream(socketserver.StreamRequestHandler):
            def handle(self):
                heard.append(self.rfile.read())

        class Journal(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
            pass

        with Journal(str(d / "journal"), Stream) as journal:  # (leaving it waits for the open streams)
            threading.Thread(target=journal.serve_forever, daemon=True).start()
            r = subprocess.run([program("veloguard-session-start"), str(bar), "an argument"], capture_output=True, text=True,
                               env={**os.environ, "VELOGUARD_JOURNAL_SOCKET": str(d / "journal"), "PATH": f"{d}:{os.environ['PATH']}"},
                               timeout=40, check=False)
            journal.shutdown()
        return r, b"".join(heard)

    def test_it_is_started_again(self):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            r, journal = self.start(d, f"""
[ $(wc -l < {d}/starts) = 1 ] || {{ echo "shown with $1"; exit 0; }}
echo '{self.LOST}' >&2
exec sleep 30""")
            self.assertEqual((r.returncode, (d / "starts").read_text()), (0, "start\nstart\n"), r.stderr)
            # under its name (sd_journal_stream_fd's header), all it said, and why there are two
            self.assertIn(b"waybar\n\n6\n1\n0\n0\n0\n", journal)
            for said in (self.LOST.encode(), b"shown with an argument", b"<4>waybar "):
                self.assertIn(said, journal)

    def test_a_late_tooltip_restarts_nothing(self):
        # the same words for a tooltip on a busy machine: the bar, long on
        # screen, was started again and the click it was about got lost
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            r, _ = self.start(d, f"""
echo '[info] Bar configured (width: 1280, height: 34) for output: Virtual-1'
echo '{self.LOST}' >&2
sleep 1""")
            self.assertEqual((r.returncode, (d / "starts").read_text()), (0, "start\n"), r.stderr)

    def test_a_mako_that_dbus_started_makes_way(self):
        # a message sent before swaync is up: D-Bus starts mako, the fallback,
        # which kept the name, and the session had no notification centre
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            (d / "mako").touch()
            systemctl = d / "systemctl"
            systemctl.write_text(f"#!/bin/sh\n[ \"$*\" = '--user stop mako.service' ] && rm -f {d}/mako\n")
            systemctl.chmod(0o755)
            r, _ = self.start(d, f"[ ! -e {d}/mako ]", "swaync")
            self.assertEqual((r.returncode, (d / "starts").read_text()), (0, "start\nstart\n"), r.stderr)

    def test_a_script_it_leaves_behind_holds_nothing_up(self):
        with tempfile.TemporaryDirectory() as d:
            began = time.monotonic()
            r, journal = self.start(Path(d), "sleep 20 &\necho last words >&2\nexit 0")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn(b"last words", journal)
            self.assertLess(time.monotonic() - began, 10)
            self.assertEqual((Path(d) / "starts").read_text(), "start\n")


class WhereThereIsNoAlbert(unittest.TestCase):
    """On ARM (and while Clean Config can't build it) veloguard-albert answers
    to `albert`: the keys open what our own menus open on that desktop."""

    def ask(self, *args: str, there: tuple[str, ...], open_already: bool = False, **env: str) -> tuple[int, str]:
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            for name, script in [("pkill", "[ $2 = wofi ]" if open_already else "exit 1"), *((n, f"echo {n} $* > {d}/opened") for n in there)]:
                (d / name).write_text(f"#!/bin/sh\n{script}\n")
                (d / name).chmod(0o755)
            r = subprocess.run([program("veloguard-albert"), *args], timeout=30, check=False, env={"PATH": f"{d}:/usr/bin:/bin", "HOME": str(d), **env})
            return r.returncode, (d / "opened").read_text().strip() if (d / "opened").exists() else ""

    def test_the_menu_that_fits_the_desktop(self):
        both = ("wofi", "rofi")
        self.assertEqual(self.ask("toggle", there=both, WAYLAND_DISPLAY="w", DISPLAY=":0"), (0, "wofi --show drun"))
        self.assertEqual(self.ask("toggle", there=both, DISPLAY=":0"), (0, "rofi -show drun"))
        self.assertEqual(self.ask("show", there=(*both, "fuzzel"), WAYLAND_DISPLAY="w"), (0, "fuzzel"))
        self.assertEqual(self.ask("toggle", there=(*both, "zenity"), WAYLAND_DISPLAY="w", XDG_CURRENT_DESKTOP="GNOME"), (1, ""))

    def test_a_second_press_closes_it_and_the_daemon_is_nothing(self):
        self.assertEqual(self.ask("toggle", there=("wofi",), open_already=True, WAYLAND_DISPLAY="w"), (0, ""))
        self.assertEqual(self.ask("hide", there=("wofi",), WAYLAND_DISPLAY="w"), (0, ""))
        self.assertEqual(self.ask(there=("wofi",), WAYLAND_DISPLAY="w"), (0, ""))


class TheTorBrowserOnArm(unittest.TestCase):
    """veloguard-tor-browser: the Tor Project's build for this processor, started
    only if their signature is on it. (curl and gpg are played here.)"""

    SIGNER = "EF6E286DDA85EA2A4BA7DE684E2C6E8793298290"

    def setUp(self):
        self.home = Path(tempfile.mkdtemp(prefix="vg-tor-"))
        self.addCleanup(shutil.rmtree, self.home, ignore_errors=True)
        bin_ = self.home / "bin"
        inside = self.home / "made/tor-browser/Browser"
        for d in (bin_, inside):
            d.mkdir(parents=True)
        (inside / "start-tor-browser").write_text(f"#!/bin/sh\necho started $* >> {self.home}/log\n")
        (inside / "start-tor-browser").chmod(0o755)
        subprocess.run(["tar", "-cJf", self.home / "archive", "-C", self.home / "made", "tor-browser"], check=True)
        url = "https://dist.torproject.org/torbrowser/16.0.4/tor-browser-linux-aarch64-16.0.4.tar.xz"
        for name, script in (("curl", f"""for last; do :; done; while [ "$1" != -o ]; do shift; done
            echo "$last" >> {self.home}/log
            case $last in *.json) echo '{{"binary": "{url}"}}' > "$2" ;; *.tar.xz) cp {self.home}/archive "$2" ;; *) : > "$2" ;; esac"""),
                             ("gpg", f"case $* in *--verify*) echo '[GNUPG:] GOODSIG 1 Tor'; echo \"[GNUPG:] VALIDSIG 2 0 $(cat {self.home}/signer)\" ;; esac"),
                             ("notify-send", f"for last; do :; done; echo \"$last\" >> {self.home}/told")):
            (bin_ / name).write_text(f"#!/bin/sh\n{script}\n")
            (bin_ / name).chmod(0o755)

    def start(self, *args: str, signer: str = SIGNER) -> tuple[int, list[str]]:
        (self.home / "signer").write_text(signer)
        (self.home / "log").write_text("")
        r = subprocess.run([program("veloguard-tor-browser"), *args], timeout=60, capture_output=True, check=False,
                           env={"PATH": f"{self.home}/bin:/usr/bin:/bin", "HOME": str(self.home)})
        return r.returncode, (self.home / "log").read_text().splitlines()

    def test_fetched_once_then_only_started(self):
        rc, log = self.start("https://example.org/", "--settings")
        self.assertEqual((rc, len(log), log[-1]), (0, 5, "started --detach https://example.org/"), log)
        self.assertEqual(self.start(), (0, ["started --detach"]))

    def test_somebody_elses_signature_starts_nothing(self):
        rc, log = self.start(signer="0" * 40)
        self.assertEqual((rc, [l for l in log if "started" in l]), (1, []))
        self.assertIn("isn't signed by the Tor Project", (self.home / "told").read_text())
        left = [p.name for p in (self.home / ".local/share/torbrowser/tbb").glob("*/*")]
        self.assertEqual(left, [".lock"] if left else [])


class TheSoundGoesToTheNewestDevice(unittest.TestCase):
    """veloguard-sound watch: earbuds, then a TV, each gets the sound as it's
    connected, and the state file says what happened. (pactl is played here:
    its cards live in a file, and `subscribe` speaks when the file changes.)"""

    PACTL = """#!/usr/bin/env python3
import json, os, sys, time
state, args = os.environ["SOUND_STATE"], sys.argv[1:]
if args == ["subscribe"]:
    seen = None
    while os.path.exists(state):
        now = os.stat(state).st_mtime_ns
        if seen not in (None, now):
            print("Event 'change' on server #0", flush=True)
        seen = now
        time.sleep(0.02)
    sys.exit()
with open(state) as f:
    s = json.load(f)
if args[-1] == "cards":
    print(json.dumps([{"name": c["name"], "active_profile": "on", "profiles": {},
                       "properties": {"object.id": c["name"], "device.bus": c["bus"], "device.description": c["desc"],
                                      "device.plugged.usec": str(c["plugged"])},
                       "ports": {"analog-output": {"type": c["type"], "availability": "availability unknown",
                                                   "description": c["desc"], "priority": 1, "profiles": ["on"]}}}
                      for c in s["cards"]]))
elif args[-1] == "sinks":
    print(json.dumps([{"index": i, "name": "sink-" + c["name"], "active_port": "analog-output",
                       "ports": [{"name": "analog-output"}], "properties": {"device.id": c["name"]}}
                      for i, c in enumerate(s["cards"])]))
elif args[0] == "get-default-sink":
    print(s["default"])
elif args[0] == "set-default-sink":
    s["default"] = args[1]
    with open(state + ".new", "w") as f:
        json.dump(s, f)
    os.replace(state + ".new", state)
    with open(state + ".chosen", "a") as f:
        print(args[1], file=f)
"""

    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="vg-sound-"))
        self.addCleanup(shutil.rmtree, self.dir, ignore_errors=True)
        (self.dir / "pactl").write_text(self.PACTL)
        (self.dir / "pactl").chmod(0o755)
        self.cards = [self.card("builtin", "pci", "Speaker", "Speakers")]
        self.plug("sink-builtin")

    @staticmethod
    def card(name: str, bus: str, kind: str, desc: str) -> dict:
        return {"name": name, "bus": bus, "type": kind, "desc": desc, "plugged": time.monotonic_ns() // 1000}

    def plug(self, default: str) -> None:
        (self.dir / "next").write_text(json.dumps({"cards": self.cards, "default": default}))
        os.replace(self.dir / "next", self.dir / "state")

    def told(self, why: str, what: str) -> list[str]:
        """The active output's names, once the state file says this."""
        end = time.monotonic() + 8
        while True:
            try:
                said = json.loads((self.dir / "veloguard/sound.json").read_text())
            except FileNotFoundError:
                said = {}
            if (said.get("why"), said.get("what")) == (why, what):
                return [o["name"] for o in said["outputs"] if o["active"]]
            self.assertLess(time.monotonic(), end, said)
            time.sleep(0.02)

    def test_buds_then_a_tv_then_back(self):
        env = {**os.environ, "PATH": f"{self.dir}:{os.environ['PATH']}", "XDG_RUNTIME_DIR": str(self.dir),
               "SOUND_STATE": str(self.dir / "state")}
        watch = subprocess.Popen([program("veloguard-sound"), "watch"], env=env, start_new_session=True)
        self.addCleanup(watch.wait)
        self.addCleanup(os.killpg, watch.pid, signal.SIGKILL)   # ours alone, with its `subscribe`
        self.assertEqual(self.told("", ""), ["Speakers"])
        self.cards.append(self.card("bluez_card.buds", "bluetooth", "Headset", "My Buds"))
        self.plug("sink-builtin")
        self.assertEqual(self.told("connected", "My Buds"), ["My Buds"])
        self.cards.append(self.card("telly", "usb", "Analog", "Living Room"))
        self.plug("sink-bluez_card.buds")
        self.assertEqual(self.told("connected", "Living Room"), ["Living Room"])
        self.cards.pop()
        self.plug("sink-bluez_card.buds")          # as the session manager goes back by itself
        self.assertEqual(self.told("gone", "Living Room"), ["My Buds"])
        self.assertEqual((self.dir / "state.chosen").read_text().split(), ["sink-bluez_card.buds", "sink-telly"])


class TheQuickPanelAsksTheMachine(unittest.TestCase):
    """The quick panel's state comes from one shell command. On a computer
    without Bluetooth its tool waits for a service that never comes, and the
    panel showed nothing but its defaults, for good: "Wi-Fi off", volume 0%."""

    QML = REPO / "iso/airootfs/etc/xdg/quickshell/veloguard/shell.qml"
    SAYS = {  # a computer without radios, backlight and Bluetooth
        "wpctl": "case $2 in *SINK*) echo 'Volume: 0.40 [MUTED]' ;; *) exit 1 ;; esac",
        "brightnessctl": """case "$*" in *"-c backlight"*) exit 1 ;; *) echo 'input1::numlock,leds,1,100%,1' ;; esac""",
        "nmcli": "echo enabled", "rfkill": ":", "bluetoothctl": "exec sleep 60", "veloguard-vpn": "exit 1",
        "veloguard-netid": "printf 'wired\\twired:52\\tCable\\twired\\tenp0s1\\n'", "veloguard-session": "echo false",
    }

    def test_every_answer_arrives_even_when_one_never_comes(self):
        qml = self.QML.read_text()
        words = qml.split("id: stateProc", 1)[1].split("command: [", 1)[1].split("\n        stdout:", 1)[0]
        command = "".join(json.loads(w) for w in re.findall(r'"(?:[^"\\]|\\.)*"', words)[2:])
        with tempfile.TemporaryDirectory() as d:
            for name, script in self.SAYS.items():
                (Path(d) / name).write_text(f"#!/bin/sh\n{script}\n")
                (Path(d) / name).chmod(0o755)
            r = subprocess.run(["sh", "-c", command], capture_output=True, text=True, timeout=20, check=False,
                               env={**os.environ, "PATH": f"{d}:{os.environ['PATH']}"})
        said = dict(line.split("=", 1) for line in r.stdout.splitlines())
        self.assertIn(said.pop("bt"), ("none", "0"), r.stderr)           # ("0": the tests' machine has an adapter)
        self.assertIn(said.pop("wifi"), ("none", "enabled"))
        self.assertEqual(said, {"vol": "Volume: 0.40 [MUTED]", "mic": "", "bri": "", "net": "Cable",
                                "vpn": "0", "air": "0", "night": "0", "dnd": "false"})
        # and each is taken as it comes, not when the last one is there
        self.assertIn("SplitParser { onRead: line => root.learn(line) }", qml)
        self.assertEqual({k for k in said} | {"bt", "wifi"}, set(re.findall(r'k === "(\w+)"', qml)))


class IsoBuildFromAFreshClone(unittest.TestCase):
    """`bash iso/build.sh` as the README says, on a fresh clone: WORK defaults
    to $REPO/work/<flavour>, whose parent doesn't exist yet — mkarchiso's
    realpath failed on it before building anything. (CI passes WORK=/tmp/work.)
    mkarchiso still creates WORK itself (so -r removes it); only its parent."""

    def test_the_work_directorys_parent_is_made(self):
        sh = (REPO / "iso/build.sh").read_text()
        mk = sh.index('mkdir -p "$(dirname "$WORK")"')
        self.assertLess(mk, sh.index("mkarchiso -v"))
        self.assertNotIn('mkdir -p "$WORK"', sh)


if __name__ == "__main__":
    unittest.main()
