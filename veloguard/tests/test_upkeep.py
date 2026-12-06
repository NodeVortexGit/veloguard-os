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
import stat
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

from guardd import watch

FAKE_NOTIFY = textwrap.dedent("""\
    #!/usr/bin/env python3
    # a stand-in notify-send: logs its argv; --wait waits (for an action that
    # may never come) unless FAKE_ACTION says what was clicked
    import json, os, sys, time
    with open(os.environ["FAKE_LOG"], "a") as f:
        f.write(json.dumps(sys.argv[1:]) + "\\n")
    print("42", flush=True)
    if "--wait" in sys.argv:
        if os.environ.get("FAKE_ACTION"):
            print(os.environ["FAKE_ACTION"], flush=True)
            sys.exit(0)
        time.sleep(30)
""")


class ActionNotificationsExpire(unittest.TestCase):
    """A notification with actions is a consent surface, like the Approve /
    Deny dialog: it gets the same lifetime (no answer = nothing is done) —
    not a notify-send process waiting forever in the guard's cgroup."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = Path(self.tmp.name)
        fake = d / "notify-send"
        fake.write_text(FAKE_NOTIFY)
        fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
        self.log = d / "calls.jsonl"
        env = {"PATH": f"{d}:{os.environ['PATH']}", "FAKE_LOG": str(self.log)}
        self.env = mock.patch.dict(os.environ, env)
        self.env.start()

    def tearDown(self):
        self.env.stop()
        self.tmp.cleanup()

    def calls(self):
        return [json.loads(l) for l in self.log.read_text().splitlines()] if self.log.exists() else []

    def test_the_balloon_expires_with_the_consent_window(self):
        self.assertEqual(watch.ACTION_TTL, 120)                  # the dialog's 2 minutes
        argv = watch.action_argv("Title", "Body", [("kill", "Kill it")], "critical", None)
        self.assertIn("--wait", argv)
        i = argv.index("-t")
        self.assertEqual(argv[i + 1], "120000")
        self.assertNotIn("0", argv[i + 1:i + 2])

    def test_no_answer_means_nothing_is_done(self):
        clicked = []
        with mock.patch.object(watch, "ACTION_TTL", 0.5):
            t0 = time.monotonic()
            watch.await_action(watch.action_argv("Caught", "evil.sh", [("kill", "Kill")], "critical", None),
                               "Caught", "evil.sh", clicked.append)
            took = time.monotonic() - t0
        self.assertLess(took, 10)                                # it ended: nothing waits on
        self.assertEqual(clicked, [])                            # no answer: no action
        calls = self.calls()
        self.assertEqual(len(calls), 2, calls)
        left = calls[1]                                          # the balloon, as a plain note
        self.assertEqual(left[left.index("-r") + 1], "42")
        self.assertNotIn("--wait", left)
        self.assertFalse(any(a == "-A" for a in left))
        self.assertIn("nothing was done", left[-1])

    def test_the_note_says_how_to_decide_later(self):
        with mock.patch.object(watch, "ACTION_TTL", 0.5):
            watch.await_action(watch.action_argv("Frozen: x", "b", [("kill", "Kill")], "critical", None),
                               "Frozen: x", "b", None, later="It stays frozen; decide later: veloguard-agent ask --incident 7")
        self.assertIn("veloguard-agent ask --incident 7", self.calls()[1][-1])

    def test_an_answer_runs_its_action(self):
        clicked = []
        os.environ["FAKE_ACTION"] = "kill"
        watch.await_action(watch.action_argv("Caught", "evil.sh", [("kill", "Kill")], "critical", None),
                           "Caught", "evil.sh", clicked.append)
        self.assertEqual(clicked, ["kill"])
        self.assertEqual(len(self.calls()), 1)                   # nothing left behind to tidy

    def test_veloguard_notify_waits_no_longer_either(self):
        # the incident balloon (critical: most notification daemons keep
        # those, whatever -t says) is bounded by the same 2 minutes
        src = (HERE.parents[1] / "desktop/bin/veloguard-notify").read_text()
        self.assertIn("timeout 120 notify-send", src)
        self.assertIn("-t 120000 --wait", src)
        self.assertNotIn("-t 20000 --wait", src)
        self.assertIn('-r "$nid"', src)                          # left as a plain note


class WakePhrase(unittest.TestCase):
    """A phrase the spotter can't listen for makes the daemon listen for the
    built-in one — it has to: there's nothing else it could spot. But it says
    so, only a phrase problem does that, and a new phrase takes effect."""

    def setUp(self):
        from guardd import voice
        self.voice = voice
        self.addCleanup(setattr, voice, "_wake_fallback", None)

        class FakeEngines:
            spellable = {voice.DEFAULT_WAKE}  # noqa: RUF012 — the test adds to it on purpose
            boom = None

            def __init__(self, models, phrase):
                if FakeEngines.boom:
                    raise FakeEngines.boom
                if phrase not in FakeEngines.spellable:
                    raise voice.WakePhraseError(f"wake phrase {phrase!r}: the spotter can't spell ['▁AKI']")
                self.phrase = phrase
        self.Fake = FakeEngines
        self.pref = "hey akira"
        for p in (mock.patch.object(voice, "Engines", FakeEngines),
                  mock.patch.object(voice.memory, "get_pref",
                                    lambda k, d=None: self.pref if k == "wake_word" else d)):
            p.start()
            self.addCleanup(p.stop)

    def test_punctuation_is_a_phrase_problem(self):
        with self.assertRaises(self.voice.WakePhraseError):
            self.voice.wake_tokens("Hey, Akira!", Path("/nonexistent"))
        self.assertTrue(issubclass(self.voice.WakePhraseError, ValueError))   # setup's check still catches it

    def test_falls_back_says_why_and_recovers(self):
        eng, problem = self.voice.load_engines(Path("/models"))
        self.assertEqual(eng.phrase, "hey guard")
        self.assertIn("hey akira", problem)
        self.assertEqual(self.voice.WAKE_WORD(), "hey guard")    # what it really listens for
        self.Fake.spellable.add("hey akira")                     # a phrase it can spell, next start
        eng, problem = self.voice.load_engines(Path("/models"))
        self.assertEqual((eng.phrase, problem), ("hey akira", None))
        self.assertEqual(self.voice.WAKE_WORD(), "hey akira")    # the old fallback doesn't stick

    def test_other_engine_errors_are_not_blamed_on_the_phrase(self):
        self.Fake.boom = ValueError("bad model file")
        with self.assertRaises(ValueError) as cm:
            self.voice.load_engines(Path("/models"))
        self.assertNotIsInstance(cm.exception, self.voice.WakePhraseError)
        self.assertIsNone(self.voice._wake_fallback)

    def test_the_person_is_told(self):
        with mock.patch.object(self.voice.shutil, "which", return_value="/usr/bin/notify-send"), \
             mock.patch.object(self.voice.subprocess, "run") as run:
            self.voice.tell_wake_problem("wake phrase 'hey, akira!': letters and spaces only")
        argv = run.call_args[0][0]
        self.assertEqual(argv[0], "notify-send")
        self.assertIn("hey, akira!", argv[-1])
        self.assertIn("Hey Guard", argv[-1])
        self.assertIn("veloguard setup", argv[-1])

    def test_setup_restarts_a_running_daemon_for_a_new_phrase(self):
        from guardd import __main__ as cli
        for old, new, restarts in (("hey guard", "hey akira", True), ("hey akira", "hey akira", False)):
            self.pref = old
            with tempfile.TemporaryDirectory() as d, \
                 mock.patch.object(cli, "_ask", return_value=new), \
                 mock.patch.object(cli.voice, "models_dir", return_value=Path(d)), \
                 mock.patch.object(cli.memory, "set_pref") as setp, \
                 mock.patch("subprocess.run") as run, \
                 mock.patch("sys.stdout"):
                cli._setup_voice()
                setp.assert_called_once_with("wake_word", new)
                calls = [c[0][0] for c in run.call_args_list]
                self.assertEqual(["systemctl", "--user", "try-restart", "veloguard-voice.service"] in calls,
                                 restarts, calls)


REPO = HERE.parents[1]
CONNECT = REPO / "desktop/bin/veloguard-agent-connect"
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
        if os.geteuid() == 0:                             # the script won't run as root
            for p in [d, *d.rglob("*")]:
                os.chown(p, 65534, 65534)

    def connect(self, *args, ok=True, **extra):
        env = {"PATH": f"{self.bin}:/usr/bin:/bin", "HOME": str(self.home), "FAKE_LOG": str(self.log),
               "VELOGUARD_AGENTS_SHARE": str(self.share), "LC_ALL": "C", **extra}
        pre = ["setpriv", "--reuid=65534", "--regid=65534", "--clear-groups", "--"] if os.geteuid() == 0 else []
        r = subprocess.run([*pre, "bash", str(CONNECT), *args], env=env, capture_output=True, text=True,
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
        subprocess.run([*pre, "bash", str(CONNECT), "--refresh"], env=env, capture_output=True, timeout=60,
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
        from guardd import updater
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / "last-run.json").write_text(json.dumps({"actions": [
                {"op": "replace", "path": "usr/share/veloguard/agents/agent-plugin/veloguard/skills/x/SKILL.md"}]}))
            seen = []

            def run(cmd, *a, **k):
                seen.append(list(cmd))
                return subprocess.CompletedProcess(cmd, 0, "1000 akira\n" if cmd[0] == "loginctl" else "", "")
            with mock.patch.object(updater, "UPGRADE_STATE", Path(d)), \
                 mock.patch.object(updater, "_booted", return_value=True), \
                 mock.patch.object(updater.subprocess, "run", side_effect=run):
                updater._after_deploy()
        self.assertIn(["systemctl", "--user", "-M", "akira@", "start", "--no-block",
                       "veloguard-agent-refresh.service"], seen)


class ConfigUpdatesWaiting(unittest.TestCase):
    """An update leaves its version of a config you edited beside it (.vgnew,
    pacman's rule) and says so once. A firewall policy you never take in is
    worth more than that: `veloguard update status` and the agent's
    system_state keep listing it until it's merged (or the .vgnew deleted)."""

    def setUp(self):
        from guardd import updater
        self.updater = updater
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root, state = Path(self.tmp.name) / "root", Path(self.tmp.name) / "state"
        (root / "etc/veloguard").mkdir(parents=True)
        (root / "etc/veloguard/open-ports").write_text("tcp 53317\nudp 53317\n")     # yours
        (root / "etc/veloguard/open-ports.vgnew").write_text("# the release's\n")
        (root / "etc/veloguard/other").write_text("x\n")
        state.mkdir()
        (state / "manifest.json").write_text(json.dumps({
            "commit": "b" * 40, "time": "2026-11-29T10:00:00+0000",
            "files": {"etc/veloguard/open-ports": {}, "etc/veloguard/other": {}}}))
        for p in (mock.patch.object(updater, "ROOT", root), mock.patch.object(updater, "UPGRADE_STATE", state)):
            p.start()
            self.addCleanup(p.stop)
        self.root = root

    def test_listed_until_merged(self):
        self.assertEqual(self.updater.pending_merges(), ["/etc/veloguard/open-ports"])
        (self.root / "etc/veloguard/open-ports.vgnew").unlink()          # merged
        self.assertEqual(self.updater.pending_merges(), [])

    def test_update_status_says_so(self):
        with mock.patch.object(self.updater, "kernel_update_pending", return_value=None), \
             mock.patch.object(self.updater, "local_kernel_version", return_value="none"):
            out = self.updater.update_status()
        self.assertIn("diff -u /etc/veloguard/open-ports /etc/veloguard/open-ports.vgnew", out)

    def test_the_agent_sees_it(self):
        from guardd import osstate
        with mock.patch.object(osstate, "_run", return_value=(1, "")), \
             mock.patch.object(osstate, "_json", return_value=[]):
            g = osstate._guard()
        self.assertEqual(g["config_updates_waiting"], ["/etc/veloguard/open-ports"])



class ClaudeErrorsSayWhat(unittest.TestCase):
    """A model id the API doesn't know was only a bare "Claude API error 404"
    at the first question: the error now names the model, says what the API
    said, and where to change it. (Nothing checks ids against a list here —
    new models come out; the API is the one that knows.)"""

    def post(self, code, body):
        import io
        import urllib.error

        from guardd import ai_adapter
        a = ai_adapter.ClaudeAdapter(model="no-such-model", api_key="sk-test")
        err = urllib.error.HTTPError(a.API, code, "x", {}, io.BytesIO(body))
        with mock.patch.object(ai_adapter.urllib.request, "urlopen", side_effect=err), \
             self.assertRaises(RuntimeError) as cm:
            a._post("sys", "hi", 10)
        return str(cm.exception)

    def test_an_unknown_model(self):
        msg = self.post(404, b'{"type":"error","error":{"type":"not_found_error","message":"model: no-such-model"}}')
        self.assertIn("404", msg)
        self.assertIn("not_found_error", msg)
        self.assertIn("'no-such-model'", msg)
        self.assertIn("guardd model claude", msg)

    def test_a_bad_key_and_a_body_that_isnt_json(self):
        self.assertIn("guardd key claude", self.post(401, b'{"type":"error","error":{"type":"authentication_error"}}'))
        self.assertTrue(self.post(500, b"<html>oops</html>").startswith("Claude API error 500"))
        self.assertNotIn("sk-test", self.post(401, b"{}"))            # never the key


    def test_setting_a_model_asks_the_api_first(self):
        import io
        import urllib.error

        from guardd import __main__ as cli
        from guardd import ai_adapter

        def answer(code):
            def urlopen(req, timeout=None):
                self.assertTrue(req.full_url.endswith("/v1/models/no-such-model"))
                if code == 200:
                    return io.BytesIO(b'{"id": "no-such-model"}')
                raise urllib.error.HTTPError(req.full_url, code, "x", {}, io.BytesIO(b"{}"))
            return urlopen
        for code, stored in ((404, False), (200, True), (503, True)):      # 503: can't tell — kept
            with mock.patch.object(cli.state, "get_key", return_value="sk-test"), \
                 mock.patch.object(cli.state, "set_model") as setm, \
                 mock.patch.object(cli, "record"), \
                 mock.patch.object(ai_adapter.urllib.request, "urlopen", side_effect=answer(code)), \
                 mock.patch("sys.stdout"), mock.patch("sys.stderr"):
                rc = cli.main(["model", "claude", "no-such-model"])
            self.assertEqual((rc == 0, setm.called), (stored, stored), code)
        # the other ways in: guardd use claude <model>, and the setup wizard
        with mock.patch.object(cli.state, "get_key", return_value="sk-test"), \
             mock.patch.object(cli.state, "set_model") as setm, \
             mock.patch.object(cli.state, "set_active") as seta, \
             mock.patch.object(cli, "record"), \
             mock.patch.object(ai_adapter.urllib.request, "urlopen", side_effect=answer(404)), \
             mock.patch("sys.stdout"), mock.patch("sys.stderr"):
            self.assertEqual(cli.main(["use", "claude", "no-such-model"]), 2)
            self.assertFalse(setm.called or seta.called)
            with mock.patch.object(cli, "_ask", side_effect=["", "no-such-model"]), \
                 mock.patch.object(cli.state, "model_for", return_value="the-old-one"):
                cli._setup_claude()
            self.assertFalse(setm.called)                       # kept the old one



class ConfigSaysWhatRuns(unittest.TestCase):
    def test_every_brain_is_a_choice_and_state_wins(self):
        cfg = json.loads((REPO / "veloguard/config.json").read_text())
        plugins = sorted(p.stem for p in (REPO / "desktop/agents/plugins").glob("*.json"))
        self.assertTrue(plugins)
        for name in ["mock", "snn", "claude", "ollama", *plugins]:
            self.assertIn(name, cfg["_choices"], name)
        self.assertIn("state.json", cfg["_note"])                       # where the choice really lives
        self.assertEqual(cfg["adapter"], "mock")                        # the factory default, unchanged



class AnyLocalVoice(unittest.TestCase):
    """VELOGUARD_TTS=cmd: any local TTS speaks the answers — a command
    template (VELOGUARD_TTS_CMD) with {text} and, for engines that write a
    file instead of playing it, {wav}. No stand-in binary needed (Kokoro ran
    through a fake `indextts2` that exec'd another program)."""

    def setUp(self):
        from guardd import voice
        self.voice = voice
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.d = Path(self.tmp.name)
        self.log = self.d / "argv.jsonl"
        for name, body in {
            # the owner's agent's own: speaks by itself (af_bella)
            "akira-tts": 'import json,os,sys\nopen(os.environ["LOG"],"a").write(json.dumps(sys.argv[1:])+"\\n")',
            # one that writes a WAV and leaves the playing to us
            "file-tts": 'import json,os,sys\nopen(os.environ["LOG"],"a").write(json.dumps(sys.argv[1:])+"\\n")\n'
                        'out=sys.argv[sys.argv.index("--out")+1]\nopen(out,"wb").write(b"RIFF....WAVE")',
            # one that reads the text on stdin
            "stdin-tts": 'import json,os,sys\nopen(os.environ["LOG"],"a").write(json.dumps(["stdin",sys.stdin.read()])+"\\n")',
            "paplay": 'import json,os,sys\nopen(os.environ["LOG"],"a").write(json.dumps(["paplay"]+sys.argv[1:])+"\\n")',
        }.items():
            p = self.d / name
            p.write_text(f"#!{sys.executable}\n{body}\n")
            p.chmod(0o755)
        env = {"PATH": f"{self.d}:{os.environ['PATH']}", "LOG": str(self.log), "VELOGUARD_TTS": "cmd"}
        p = mock.patch.dict(os.environ, env)
        p.start()
        self.addCleanup(p.stop)

    def said(self, template, text):
        procs = []
        with mock.patch.dict(os.environ, {"VELOGUARD_TTS_CMD": template}):
            self.voice.speak(text, procs.append)
        calls = [json.loads(l) for l in self.log.read_text().splitlines()] if self.log.exists() else []
        return calls, procs

    def test_the_owners_voice_without_a_shim(self):
        calls, procs = self.said("akira-tts --voice af_bella --text {text}", "You're on Cafe Guest.")
        self.assertEqual(calls, [["--voice", "af_bella", "--text", "You're on Cafe Guest."]])
        self.assertEqual(len(procs), 1)                               # ✕ can stop it mid-sentence

    def test_the_answer_is_one_argument_never_a_shell(self):
        nasty = 'a"; touch /tmp/pwned; echo "b $(id) `id` {wav}'
        calls, _ = self.said("akira-tts --text={text}", nasty)
        self.assertEqual(calls, [["--text=" + nasty]])

    def test_a_tts_that_writes_a_wav_is_played(self):
        calls, procs = self.said("file-tts --voice x --out {wav} {text}", "hello")
        self.assertEqual(calls[0][:3], ["--voice", "x", "--out"])
        self.assertTrue(calls[0][3].endswith(".wav"))
        self.assertEqual(calls[1], ["paplay", calls[0][3]])             # the player gets the file
        self.assertEqual(len(procs), 1)                                # the player is what ✕ stops

    def test_no_text_placeholder_means_stdin(self):
        calls, _ = self.said("stdin-tts", "read me")
        self.assertEqual(calls, [["stdin", "read me"]])

    def test_misconfigured_is_silent_not_a_crash(self):
        for template in ("", "no-such-tts-binary {text}", 'unbalanced "quote {text}'):
            calls, procs = self.said(template, "x")
            self.assertEqual((calls, procs), ([], []), template)



class KernelForThisArchOnly(unittest.TestCase):
    """ARM, step one: a manifest names a kernel per architecture, and a
    machine is only ever offered its own. Every manifest so far has one
    block — the x86_64 kernel — and keeps working as that."""

    K86 = {"version": "7.0", "base_tag": "v7.0", "package": "linux-veloguard-7.0-1-x86_64.pkg.tar.zst",  # noqa: RUF012 — read-only fixture
           "artifact": "https://example.invalid/k86.pkg.tar.zst", "sha256": "a" * 64}
    KARM = {"version": "7.0", "base_tag": "v7.0", "package": "linux-veloguard-7.0-1-aarch64.pkg.tar.zst",  # noqa: RUF012 — read-only fixture
            "artifact": "https://example.invalid/karm.pkg.tar.zst", "sha256": "b" * 64}

    def setUp(self):
        from guardd import updater
        self.u = updater

    def on(self, machine):
        return mock.patch.object(self.u, "machine", return_value=machine)

    def test_the_old_single_block_is_x86_64s(self):
        m = {"kernel": self.K86}
        with self.on("x86_64"):
            self.assertEqual(self.u.kernel_block(m), self.K86)
        with self.on("aarch64"):
            self.assertEqual(self.u.kernel_block(m), {})

    def test_per_arch_blocks(self):
        m = {"kernel": {"x86_64": self.K86, "aarch64": self.KARM}}
        with self.on("x86_64"):
            self.assertEqual(self.u.kernel_block(m), self.K86)
        with self.on("aarch64"):
            self.assertEqual(self.u.kernel_block(m), self.KARM)
        with self.on("riscv64"):
            self.assertEqual(self.u.kernel_block(m), {})

    def test_an_arm_machine_isnt_offered_the_x86_kernel(self):
        with self.on("aarch64"), \
             mock.patch.object(self.u, "load_manifest", return_value={"kernel": self.K86}), \
             mock.patch.object(self.u, "local_kernel_version", return_value="none"):
            k = self.u.check()["domains"]["kernel"]
            self.assertFalse(k["update_available"])
            self.assertIn("aarch64", k["note"])
            with self.assertRaises(self.u.NotOffered):
                self.u.stage_kernel(dry_run=True)

    def test_a_misfiled_package_is_refused(self):
        m = {"kernel": {"aarch64": self.K86}}                  # the x86 package under aarch64
        with self.on("aarch64"), self.assertRaises(self.u.NotOffered) as cm:
            self.u._kernel_artifacts(self.u.kernel_block(m))
        self.assertIn("x86_64", str(cm.exception))


class KernelChannelRetired(unittest.TestCase):
    """2026-12-06: the owner retired the VeloGuard kernel channel. Its config
    was 92% Arch's stock one, hardening included, and a channel that lags is
    worse than the distribution's kernel. The next signed manifest carries no
    kernel block. Machines must read that as "keep your kernel": no update, a
    plain note instead of "none → None", and never a stale staged kernel."""

    def setUp(self):
        from guardd import updater
        self.u = updater

    def kernel_line(self, installed):
        with mock.patch.object(self.u, "load_manifest", return_value={"veloguard": {"version": "0.1.1"}}), \
             mock.patch.object(self.u, "local_kernel_version", return_value=installed), \
             mock.patch.object(self.u, "running_kernel_version", return_value="7.3.6"):
            return self.u.check()["domains"]["kernel"]

    def test_a_stock_kernel_is_told_it_stays(self):
        k = self.kernel_line("none")
        self.assertFalse(k["update_available"])
        self.assertEqual((k["current"], k["latest"]), ("7.3.6", "not offered"))
        self.assertIn("distribution's kernel stays", k["note"])

    def test_a_veloguard_kernel_is_told_to_go(self):
        k = self.kernel_line("7.0")
        self.assertFalse(k["update_available"])
        self.assertEqual(k["current"], "7.0")
        self.assertIn("retired", k["note"])
        self.assertIn("remove linux-veloguard", k["note"])

    def test_a_stale_stage_is_dropped_not_installed(self):
        with tempfile.TemporaryDirectory() as d:
            stage = Path(d)
            (stage / "pending.json").write_text('{"version": "7.0"}')
            with mock.patch.object(self.u, "KERNEL_STAGE", stage), \
                 mock.patch.object(self.u, "load_manifest", return_value={"veloguard": {}}):
                with self.assertRaises(self.u.NotOffered):
                    self.u.stage_kernel(dry_run=True)          # a dry run changes nothing
                self.assertTrue((stage / "pending.json").exists())
                with self.assertRaises(self.u.NotOffered):
                    self.u.stage_kernel(dry_run=False)
                self.assertFalse((stage / "pending.json").exists())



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
            r = subprocess.run([str(REPO / "desktop/bin/veloguard-session-start"), "sh", "-c",
                                f"echo ran > {d / 'ran'}"], env=env, capture_output=True, text=True,
                               timeout=30, check=False)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertTrue((d / "ran").exists())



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



class SandboxTiersAreSaid(unittest.TestCase):
    """A machine says which sandbox tiers it has — a Pi 5 may have no micro-VM
    (Firecracker, KVM) — in system_state, before any sandbox_run fails."""

    def test_system_state_names_a_missing_tier_and_why(self):
        from guardd import microvm, osstate
        with mock.patch.object(osstate, "_run", return_value=(1, "")), \
             mock.patch.object(osstate, "_json", return_value=[]), \
             mock.patch.object(microvm, "ready", return_value=(False, "no access to /dev/kvm")), \
             mock.patch.object(osstate.shutil, "which", side_effect=lambda b: "/usr/bin/bwrap" if b == "bwrap" else None):
            g = osstate._guard()
        self.assertEqual(g["sandbox"], {"namespaces": True, "microvm": False,
                                        "microvm_missing": "no access to /dev/kvm"})
        with mock.patch.object(osstate, "_run", return_value=(1, "")), \
             mock.patch.object(osstate, "_json", return_value=[]), \
             mock.patch.object(microvm, "ready", return_value=(True, "ready")):
            self.assertTrue(osstate._guard()["sandbox"]["microvm"])


if __name__ == "__main__":
    unittest.main()
