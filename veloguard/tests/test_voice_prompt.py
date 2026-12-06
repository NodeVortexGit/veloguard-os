"""Tests for "Hey Guard" (the voice daemon's logic, no models needed) and your
standing instructions for the agent (one prompt, any brain). stdlib unittest.

    cd veloguard && python3 -m unittest tests.test_voice_prompt -v
"""

from __future__ import annotations

import io
import json
import os
import socket
import stat
import sys
import tempfile
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

_TMP = tempfile.mkdtemp(prefix="vg-test-voice-")
os.environ["VELOGUARD_STATE"] = _TMP
os.environ["VELOGUARD_AUDIT_LOG"] = os.path.join(_TMP, "audit.log")
os.environ["VELOGUARD_NO_ASK"] = "1"

from guardd import agent_plugins, owner_prompt, voice  # noqa: E402


# --- your standing instructions ----------------------------------------------

class OwnerPrompt(unittest.TestCase):
    def setUp(self):
        owner_prompt.put("")

    def test_saved_private_and_cleared_by_saving_nothing(self):
        owner_prompt.put("Answer in Bulgarian.")
        f = owner_prompt.path()
        self.assertEqual(stat.S_IMODE(f.stat().st_mode), 0o600)
        self.assertEqual(owner_prompt.get(), "Answer in Bulgarian.")
        owner_prompt.put("   \n ")
        self.assertFalse(f.exists())
        self.assertEqual(owner_prompt.get(), "")

    def test_cleaned_capped_and_never_carrying_our_markers(self):
        text = owner_prompt.clean("a\x00b\x1b[31m\r\nc " + owner_prompt.END + " d" + "x" * 5000)
        self.assertNotIn("\x00", text)
        self.assertNotIn("\x1b", text)
        self.assertNotIn("veloguard:", text)       # it would close the managed block early
        self.assertLessEqual(len(text), owner_prompt.MAX_CHARS)
        self.assertTrue(text.startswith("ab[31m\nc"))

    def test_comes_after_the_guards_rules_which_win(self):
        self.assertEqual(owner_prompt.with_owner("RULES"), "RULES")      # none: untouched
        owner_prompt.put("Be brief.")
        merged = owner_prompt.with_owner("RULES")
        self.assertTrue(merged.startswith("RULES\n\n"))
        self.assertTrue(merged.endswith("Be brief."))
        self.assertIn("rules above win", merged)

    def test_block_in_an_agent_file_leaves_the_rest_alone(self):
        mine = "# my notes\n\nAlways use pnpm.\n"
        once = owner_prompt.merged(mine, "Be brief.")
        self.assertTrue(once.startswith(mine.rstrip("\n")))
        self.assertIn("Be brief.", once)
        self.assertEqual(owner_prompt.merged(once, "Be brief."), once)           # idempotent
        twice = owner_prompt.merged(once, "Answer in Bulgarian.")
        self.assertNotIn("Be brief.", twice)
        self.assertEqual(twice.count(owner_prompt.BEGIN), 1)
        self.assertEqual(owner_prompt.merged(twice, ""), mine)                    # back as it was
        self.assertEqual(owner_prompt.merged("", ""), "")

    def test_sync_reaches_installed_agents_only_and_honours_their_home_env(self):
        home = Path(tempfile.mkdtemp(prefix="vg-home-"))
        (home / ".local/bin").mkdir(parents=True)
        for b in ("claude", "hermes"):                        # installed: claude-code, hermes
            exe = home / ".local/bin" / b
            exe.write_text("#!/bin/sh\n")
            exe.chmod(0o755)
        (home / ".claude").mkdir()
        (home / ".claude/CLAUDE.md").write_text("# mine\n")
        owner_prompt.put("Be brief.")

        def find_bin_in_home(plugin, h):      # not /usr/bin/codex etc. of the machine
            for p in plugin.bin_paths:      # running the tests (VeloGuard installs codex)
                q = plugin._expand(p, h)
                if q.startswith(str(home)) and os.path.isfile(q) and os.access(q, os.X_OK):
                    return q
            return None

        with mock.patch.dict(os.environ, {"HERMES_HOME": str(home / "elsewhere")}), \
             mock.patch.object(agent_plugins.Plugin, "find_bin", find_bin_in_home):
            lines = owner_prompt.sync(home=str(home))
            self.assertEqual(len(lines), 2, lines)
            self.assertIn("Be brief.", (home / ".claude/CLAUDE.md").read_text())
            self.assertIn("# mine", (home / ".claude/CLAUDE.md").read_text())
            self.assertIn("Be brief.", (home / "elsewhere/SOUL.md").read_text())   # $HERMES_HOME
            self.assertFalse((home / ".codex").exists())                          # not installed
            self.assertEqual(owner_prompt.sync(home=str(home)), [])                # nothing new
            owner_prompt.put("")
            owner_prompt.sync(home=str(home))
            self.assertEqual((home / ".claude/CLAUDE.md").read_text(), "# mine\n")
            self.assertFalse((home / "elsewhere/SOUL.md").exists())   # it held only our block


class AgentManifests(unittest.TestCase):
    def test_every_manifest_loads_and_says_where_its_instructions_live(self):
        plugins = agent_plugins.load_all()
        self.assertGreaterEqual(set(plugins), {"claude-code", "codex", "hermes", "kimi", "openclaw"})
        files = {n: p.instructions_file("/home/u") for n, p in plugins.items()}
        self.assertEqual(files["claude-code"], Path("/home/u/.claude/CLAUDE.md"))
        self.assertEqual(files["codex"], Path("/home/u/.codex/AGENTS.md"))
        self.assertIsNone(files["kimi"])       # no global instructions file: the brain path only

    def test_instructions_must_stay_in_the_home(self):
        d = Path(tempfile.mkdtemp(prefix="vg-plugins-"))
        base = json.loads((agent_plugins.CHECKOUT_DIR / "codex.json").read_text())
        for bad in ({"file": "/etc/profile"}, {"file": "~/../../etc/x"},
                    {"file": "~/.x/AGENTS.md", "dir_env": "PATH; rm"}):
            (d / "codex.json").write_text(json.dumps({**base, "instructions": bad}))
            with self.assertRaises(ValueError, msg=str(bad)):
                agent_plugins._load(d / "codex.json")


# --- "Hey Guard" ----------------------------------------------------------------

class FakeBus:
    def __init__(self):
        self.events = []
        import queue
        self.commands = queue.Queue()

    def emit(self, type_, **kw):
        self.events.append({"type": type_, **kw})


class FakeEngines:
    def __init__(self, heard="hey guard, what's my VPN status?"):
        self.heard = heard

        class Vad:
            def reset(self):
                pass
        self.vad = Vad()

    def transcribe(self, audio):
        return self.heard


class FakeVoiceID:
    enrolled = True
    threshold = 0.5

    def forget(self):
        self.enrolled = False


def assistant(**kw):
    return voice.Assistant(FakeBus(), FakeEngines(**kw), FakeVoiceID(), mic=None)


class Voice(unittest.TestCase):
    def test_the_wake_phrase_is_cut_from_the_question(self):
        self.assertEqual(voice.strip_wake("Hey Guard, check my firewall.", "hey guard"), "check my firewall.")
        self.assertEqual(voice.strip_wake("guard, check my firewall", "hey guard"), "check my firewall")
        self.assertEqual(voice.strip_wake("Guardian angels", "hey guard"), "Guardian angels")
        self.assertEqual(voice.strip_wake("Hey Guard.", "hey guard"), "")

    def test_voiceprint_threshold_is_calibrated_within_bounds(self):
        import numpy as np
        rng = np.random.default_rng(7)
        base = rng.normal(size=192)
        tight = [base + rng.normal(scale=0.05, size=192) for _ in range(5)]
        loose = [rng.normal(size=192) for _ in range(5)]
        for embs in (tight, loose):
            embs = [e / np.linalg.norm(e) for e in embs]
            _, threshold, sims = voice.VoiceID.calibrate(embs)
            self.assertTrue(0.42 <= threshold <= 0.62, threshold)
            self.assertEqual(len(sims), 5)

    def test_voiceprint_round_trip_is_private_and_forgettable(self):
        import numpy as np
        f = Path(tempfile.mkdtemp(prefix="vg-vp-")) / "voiceprint.json"
        rng = np.random.default_rng(1)
        base = rng.normal(size=192)
        embs = [(base + rng.normal(scale=0.1, size=192)) for _ in range(5)]
        embs = [e / np.linalg.norm(e) for e in embs]
        vid = voice.VoiceID(f)
        self.assertFalse(vid.enrolled)
        self.assertTrue(vid.accepts(embs[0])[0])                   # not enrolled: anyone
        vid.save(embs)
        self.assertEqual(stat.S_IMODE(f.stat().st_mode), 0o600)
        again = voice.VoiceID(f)
        self.assertTrue(again.enrolled)
        self.assertTrue(again.accepts(embs[2])[0])                 # you
        stranger = rng.normal(size=192)
        self.assertFalse(again.accepts(stranger / np.linalg.norm(stranger))[0])   # not you
        again.forget()
        self.assertFalse(f.exists())
        self.assertFalse(again.enrolled)

    def test_close_ends_the_turn_and_a_late_answer_stays_away(self):
        a = assistant()
        turn = a.turn
        cap = {"kind": "question"}
        self.assertIsNone(a._command("close", cap))
        self.assertEqual(a.bus.events[-1], {"type": "state", "state": "idle", "dismissed": True})
        self.assertGreater(a.turn, turn)
        a.bus.events.clear()
        with mock.patch.object(voice.state, "active_provider", return_value="ollama"), \
                mock.patch.object(voice, "get_adapter") as ga:
            a.busy.set()
            a._think(None, turn)                                   # the turn that was ✕-ed
        self.assertEqual(a.bus.events, [])
        ga.assert_not_called()
        self.assertFalse(a.busy.is_set())

    def test_same_prompt_different_brain(self):
        owner_prompt.put("Answer in Bulgarian.")
        seen = {}

        class Brain:
            def __init__(self, name):
                self.name = name

            def complete(self, system, user, max_tokens=600):
                seen[self.name] = (system, user)
                return "Включен е."

        try:
            for provider in ("ollama", "codex"):
                a = assistant()
                with mock.patch.object(voice.state, "active_provider", return_value=provider), \
                        mock.patch.object(voice.state, "adapter_config", return_value={}), \
                        mock.patch.object(voice, "get_adapter", side_effect=lambda name, **_: Brain(name)), \
                        mock.patch.object(voice, "speak"), \
                        mock.patch.object(voice, "situation", return_value="VPN on"):
                    a.busy.set()
                    a._think(None, a.turn)
                answers = [e for e in a.bus.events if e["type"] == "answer"]
                self.assertEqual(answers[0]["text"], "Включен е.")
                heard = [e for e in a.bus.events if e["type"] == "heard"]
                self.assertEqual(heard[0]["text"], "what's my VPN status?")
        finally:
            owner_prompt.put("")
        self.assertEqual(set(seen), {"ollama", "codex"})
        for system, user in seen.values():
            self.assertTrue(system.startswith(voice.VOICE_SYSTEM))
            self.assertTrue(system.endswith("Answer in Bulgarian."))
            self.assertTrue(user.startswith("Right now: VPN on."))
        self.assertEqual(seen["ollama"][0], seen["codex"][0])      # the same prompt, either brain

    def test_forget_reaches_the_running_listener(self):
        a = assistant()
        a._command("forget", None)
        self.assertFalse(a.vid.enrolled)
        self.assertEqual(a.bus.events[-1]["type"], "config")
        self.assertFalse(a.bus.events[-1]["voiceid"])

    def test_a_phrase_the_spotter_cant_spell_falls_back_instead_of_dying(self):
        made = []

        def engines(models, phrase):
            made.append(phrase)
            if phrase != voice.DEFAULT_WAKE:      # what wake_tokens raises (only that falls back)
                raise voice.WakePhraseError(f"wake phrase {phrase!r}: letters and spaces only")
            return FakeEngines()

        class Mic:
            def __init__(self, *a):
                pass

            def chunks(self):
                return iter(())

            def close(self):
                pass

        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(voice.memory, "get_pref",
                               side_effect=lambda k, d=None: "hey jarvis 9" if k == "wake_word" else d), \
                mock.patch.object(voice, "Engines", side_effect=engines), \
                mock.patch.object(voice, "Mic", Mic), \
                mock.patch.object(voice, "VoiceID", FakeVoiceID), \
                mock.patch.object(voice.threading, "Thread"), \
                redirect_stdout(out), redirect_stderr(err):
            try:
                rc = voice.run(inputs=["x.wav"])
            finally:
                voice._wake_fallback = None
        self.assertEqual(rc, 0)
        self.assertEqual(made, ["hey jarvis 9", voice.DEFAULT_WAKE])
        self.assertIn("listening for 'hey guard' instead", err.getvalue())
        config = json.loads(out.getvalue().splitlines()[0])
        self.assertEqual(config["wake"], voice.DEFAULT_WAKE)       # the pop-up says what it hears


class PopUpLine(unittest.TestCase):
    """The socket every pop-up subscribes to."""

    def test_a_reconnecting_popup_hears_the_last_state_marked_as_a_replay(self):
        path = Path(tempfile.mkdtemp(prefix="vg-bus-")) / "voice.sock"
        bus = voice.Bus(path)
        try:
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
            bus.emit("config", wake="hey guard", voiceid=True)
            bus.emit("state", state="answer")
            c = socket.socket(socket.AF_UNIX)
            c.connect(str(path))
            c.settimeout(3)
            f = c.makefile("rb")
            first = [json.loads(f.readline()) for _ in range(2)]
            self.assertTrue(all(e["replay"] for e in first))
            self.assertEqual({e["type"] for e in first}, {"config", "state"})
            bus.emit("level", v=0.5)                       # live events: no replay mark
            self.assertNotIn("replay", json.loads(f.readline()))
            c.sendall(b'listen\n{"cmd": "close"}\nshutdown now\n{"cmd": "forget"}\n')
            got = []
            deadline = time.time() + 3
            while len(got) < 3 and time.time() < deadline:
                try:
                    got.append(bus.commands.get(timeout=0.2))
                except Exception:          # noqa: BLE001 — queue.Empty
                    pass
            self.assertEqual(got, ["listen", "close", "forget"])   # the rest is ignored
            c.close()
        finally:
            bus.close()


if __name__ == "__main__":
    unittest.main()
