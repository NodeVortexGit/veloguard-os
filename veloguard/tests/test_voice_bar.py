"""The "Hey Guard" card hangs from the bar on every rice: a Hey Guard button
right after the guard's shield on each bar, `veloguard-voice toggle` behind
it, and `veloguard-bar anchor` telling the card where the bar is. stdlib
unittest, no root, no display needed.

    cd veloguard && python3 -m unittest tests.test_voice_bar -v
"""

from __future__ import annotations

import importlib.machinery
import importlib.util
import io
import json
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

REPO = Path(__file__).resolve().parents[2]
DESKTOP = REPO / "desktop"
QML = REPO / "iso/airootfs/etc/xdg/quickshell/veloguard/VoicePopup.qml"
GNOME = DESKTOP / "defaults/gnome/veloguard@veloguardos/extension.js"


def load_bar():
    loader = importlib.machinery.SourceFileLoader("veloguard_bar", str(DESKTOP / "bin/veloguard-bar"))
    spec = importlib.util.spec_from_loader("veloguard_bar", loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


bar = load_bar()
SKEL = DESKTOP / "skel/.config/waybar/config.jsonc"
WAYBARS = {"hyprland": SKEL, "niri": DESKTOP / "defaults/waybar/niri.jsonc",
           "cosmic": DESKTOP / "defaults/waybar/cosmic.jsonc"}


class TheButtonIsOnEveryBar(unittest.TestCase):
    def test_waybar_right_after_the_shield(self):
        for desktop, path in WAYBARS.items():
            left = bar.jsonc(path.read_text())["modules-left"]
            self.assertEqual(left[:2], ["custom/veloguard", "custom/voice"], desktop)

    def test_waybar_module_toggles_and_sets_up(self):
        mod = bar.jsonc(SKEL.read_text())["custom/voice"]
        self.assertEqual((mod["on-click"], mod["on-click-right"]), ("veloguard-voice toggle", "veloguard-voice setup"))
        # niri and COSMIC fill it in from modules.jsonc for a config.jsonc made
        # before it existed — the same definition
        shared = bar.jsonc((DESKTOP / "defaults/waybar/modules.jsonc").read_text())["custom/voice"]
        self.assertEqual(shared, mod)
        for desktop in ("niri", "cosmic"):
            inc = bar.jsonc(WAYBARS[desktop].read_text())["include"]
            self.assertEqual(inc, ["~/.config/waybar/config.jsonc",
                                   "/usr/share/veloguard/desktop/waybar/modules.jsonc"], desktop)

    def test_the_users_own_definition_wins(self):
        with tempfile.TemporaryDirectory() as d:
            share = Path(d) / "share"
            share.mkdir()
            shutil.copy(DESKTOP / "defaults/waybar/modules.jsonc", share / "modules.jsonc")
            mine = Path(d) / "config.jsonc"
            mine.write_text('{"position": "bottom", "custom/voice": {"format": "X"}}')
            top = Path(d) / "niri.jsonc"
            top.write_text(json.dumps({"include": [str(mine), str(share / "modules.jsonc")],
                                       "modules-left": ["custom/veloguard", "custom/voice"]}))
            got = bar.waybar_settings(str(top))
            self.assertEqual(got["position"], "bottom")
            self.assertEqual(got["custom/voice"], {"format": "X"})      # (Waybar merges deeper; the key is ours)

    def test_polybar(self):
        ini = (DESKTOP / "defaults/polybar/config.ini").read_text()
        self.assertRegex(ini, r"(?m)^modules-left = veloguard voice ")
        sect = ini.split("[module/voice]", 1)[1].split("\n[", 1)[0]
        self.assertIn("click-left = veloguard-voice toggle &", sect)
        self.assertIn("click-right = veloguard-voice setup &", sect)

    def test_xfce_panel(self):
        xml = (DESKTOP / "defaults/xfce/xfce4-panel.xml").read_text()
        ids = re.findall(r'<value type="int" value="(\d+)"/>',
                         xml.split('name="plugin-ids"', 1)[1].split("</property>", 1)[0])
        self.assertEqual(ids[:2], ["1", "20"])                   # the shield, then Hey Guard
        self.assertEqual(len(ids), len(set(ids)))
        self.assertIn('<property name="plugin-20" type="string" value="genmon">\n'
                      '      <property name="command" type="string" value="veloguard-bar voice --genmon"/>', xml)
        self.assertIn('<property name="plugin-1" type="string" value="genmon">\n'
                      '      <property name="command" type="string" value="veloguard-bar veloguard --genmon"/>', xml)

    def test_genmon_button_clicks_through(self):
        r = subprocess.run([str(DESKTOP / "bin/veloguard-bar"), "voice", "--genmon"],
                           capture_output=True, text=True, check=False, env={**os.environ, "HOME": "/nonexistent"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("<txtclick>veloguard-voice toggle</txtclick>", r.stdout)

    def test_no_tooltip_over_the_card(self):
        # The card comes out right under this button: a tooltip (the pointer
        # is still on the button after the click) would sit on its seam and
        # its ✕. Waybar's and genmon's tooltips both stack above it.
        for path in (SKEL, DESKTOP / "defaults/waybar/modules.jsonc"):
            mod = bar.jsonc(path.read_text())["custom/voice"]
            self.assertIs(mod.get("tooltip"), False, path)
            self.assertNotIn("tooltip-format", mod, path)
        r = subprocess.run([str(DESKTOP / "bin/veloguard-bar"), "voice", "--genmon"],
                           capture_output=True, text=True, check=False, env={**os.environ, "HOME": "/nonexistent"})
        self.assertNotIn("<tool>", r.stdout)

    def test_gnome(self):
        js = GNOME.read_text()
        self.assertIn("addToStatusArea('veloguard-guard', this._guard, 1, 'left')", js)
        self.assertIn("addToStatusArea('veloguard-voice', this._voiceButton, 2, 'left')", js)
        self.assertIn('<method name="VoiceToggle"/>', js)
        self.assertIn("VoiceToggle() {", js)
        # held by a holder that clips at the top bar's edge, under the guard
        self.assertIn("new St.Widget({clip_to_allocation: true, visible: false})", js)
        self.assertIn("this._voice.anchorTo(this._guard)", js)
        self.assertNotIn("m.x + m.width - natW - 12", js)        # no longer the top-right corner

    @unittest.skipUnless(shutil.which("node"), "needs node")
    def test_gnome_chrome_on_every_shell_version(self):
        # GNOME ≤ 48 makes the X11 input region from chrome (only the card
        # takes clicks, not the room for its shadow); GNOME 51's layout
        # manager has no such parameter and throws "Unrecognized parameter"
        # — after it put the actor on the stage. The extension must load on
        # both (metadata: 47–52): the helper itself, run against both.
        js = GNOME.read_text()
        fn = re.search(r"^function addCardChrome\(layout, holder, card\) \{\n.*?^\}\n", js, re.DOTALL | re.MULTILINE)
        self.assertIsNotNone(fn)
        self.assertIn("addCardChrome(Main.layoutManager, this._holder, this);", js)
        harness = fn.group(0) + r"""
        function layout(params) {
            const l = {ui: [], tracked: []};
            l.track = (a, p = {}) => {
                for (const k in p)
                    if (!params.includes(k)) throw new Error(`Unrecognized parameter "${k}"`);
                if (l.tracked.some(t => t.a === a)) throw new Error('trying to re-track existing chrome actor');
                l.tracked.push({a, ...p});
            };
            l.addTopChrome = (a, p) => { l.ui.push(a); a.parent = l; l.track(a, p); };
            l.trackChrome = (a, p) => l.track(a, p);
            l.remove_child = a => { l.ui = l.ui.filter(x => x !== a); a.parent = null; };
            return l;
        }
        const out = {};
        for (const [name, params] of [['48', ['trackFullscreen', 'affectsStruts', 'affectsInputRegion']],
                                      ['51', ['trackFullscreen', 'affectsStruts']]]) {
            const l = layout(params);
            const holder = {name: 'holder', parent: null, get_parent() { return this.parent; }};
            const card = {name: 'card'};
            addCardChrome(l, holder, card);
            out[name] = {ui: l.ui.map(a => a.name),
                         tracked: l.tracked.map(t => [t.a.name, t.affectsInputRegion ?? null])};
        }
        console.log(JSON.stringify(out));
        """
        r = subprocess.run(["node", "-e", harness], capture_output=True, text=True, check=False, timeout=30)
        self.assertEqual(r.returncode, 0, r.stderr)
        got = json.loads(r.stdout)
        self.assertEqual(got["48"], {"ui": ["holder"], "tracked": [["holder", False], ["card", True]]})
        self.assertEqual(got["51"], {"ui": ["holder"], "tracked": [["holder", None], ["card", None]]})

    def test_hyprland_doesnt_fade_the_card(self):
        lua = (DESKTOP / "defaults/hypr/windows.lua").read_text()
        self.assertIn('match = { namespace = "veloguard-voice" }, no_anim = true', lua)

    def test_picom_neither_fades_nor_dims_the_card(self):
        # i3: picom faded every window in as it mapped (the card's first
        # ~200 ms out of the bar), and the card — never focused, by design —
        # always got inactive-opacity 0.80 on top of its own 0.93
        conf = (DESKTOP / "defaults/picom/picom.conf").read_text()
        rules = conf.split("opacity-rule = [", 1)[1].split("];", 1)[0]
        self.assertIn("\"100:name = 'VeloGuard voice'\"", rules)
        fades = conf.split("fade-exclude = [", 1)[1].split("];", 1)[0]
        self.assertIn("\"name = 'VeloGuard voice'\"", fades)


class TheCardHangsFromTheBar(unittest.TestCase):
    def setUp(self):
        self.qml = QML.read_text()

    def test_toggle_over_ipc(self):
        self.assertIn("function toggle(): void { v.toggle() }", self.qml)

    def test_windows_follow_the_bars_edge(self):
        self.assertNotIn("anchors { bottom: true; right: true }", self.qml)
        self.assertEqual(self.qml.count('top: v.edge !== "bottom"'), 2)             # Wayland and X11
        self.assertIn('command: ["veloguard-bar", "anchor"]', self.qml)
        self.assertIn("function spot(m)", self.qml)                                   # i3

    def test_the_bar_is_measured_once_things_settle(self):
        # Quickshell's "Config reloaded" toast is a panel: on X11 it reserves
        # its height like a dock while it's up — exactly when the card
        # measured the bar after an update reloaded the shell (y=107, not 35).
        # No success toast, and the bar looked at again after the start.
        shell = (QML.parent / "shell.qml").read_text()
        self.assertIn("function onReloadCompleted() { Quickshell.inhibitReloadPopup() }", shell)
        settle = self.qml.split("id: settle", 1)[1].split("}", 1)[0]
        self.assertIn("v.reprobe()", self.qml.split("id: settle", 1)[1].split("\n    }", 1)[0])
        self.assertIn("if (!v.shown)", self.qml.split("id: settle", 1)[1].split("\n    }", 1)[0])
        self.assertTrue(settle)

    def test_i3_places_it_when_i3_has_it(self):
        # the move went out 40 and 80 ms after mapping; on a busy i3 (picom
        # restarting) both missed and the card stayed where i3 centres new
        # floating windows, off the bar. Now also on i3's own window events.
        i3 = self.qml.split("active: !v.shell.wayland && v.shell.onI3", 1)[1].split("component Card", 1)[0]
        self.assertIn('subscriptions: ["window"]', i3)
        self.assertIn('e.change === "new" || e.change === "floating"', i3)
        self.assertIn('e.container.name === "VeloGuard voice"', i3)
        self.assertIn("i3win.spot(m)", i3.split("I3IpcListener", 1)[1])

    def test_solid_no_fade(self):
        self.assertNotIn("c.fade", self.qml)
        body = self.qml.split("id: body", 1)[1].split("clip: true", 1)[0]
        self.assertNotIn("opacity", body)
        self.assertIn("y: v.edge === \"top\" ? -tucked * height", body)

    def test_goes_back_in_as_it_was(self):
        # put away, the view is "hidden" at once — but the card still has to
        # slide into the bar: it keeps showing the last view meanwhile (not
        # an emptied card shrinking on its way in)
        self.assertIn('onViewChanged: if (view !== "hidden") face = view', self.qml)
        card = self.qml.split("component Card: Item {", 1)[1].split("component Halo", 1)[0]
        shown = card.split("onWantChanged", 1)[0].split("readonly property bool want: v.shown", 1)[1]
        shown += card.split("// what takes clicks", 1)[1]
        self.assertNotIn("v.view", shown)
        self.assertNotIn("v.live", shown)
        self.assertIn("switch (v.face) {", card)
        # GNOME's card draws from its kept face too
        js = GNOME.read_text()
        self.assertIn("const v = this._face, hero = v !== 'answer';", js)
        self.assertIn("if (view !== 'hidden')\n            this._face = view;", js)


class Anchor(unittest.TestCase):
    def test_margins(self):
        self.assertEqual(bar.margins({"margin": "6 8 0 8"}), {"top": 6, "right": 8, "bottom": 0, "left": 8})
        self.assertEqual(bar.margins({"margin": "4"}), dict.fromkeys(("top", "right", "bottom", "left"), 4))
        self.assertEqual(bar.margins({"margin": "2 10"}), {"top": 2, "right": 10, "bottom": 2, "left": 10})
        self.assertEqual(bar.margins({"margin": "1 2 3"}), {"top": 1, "right": 2, "bottom": 3, "left": 2})
        self.assertEqual(bar.margins({"margin": "5px", "margin-left": 0}), {"top": 5, "right": 5, "bottom": 5, "left": 0})
        self.assertEqual(bar.margins({}), dict.fromkeys(("top", "right", "bottom", "left"), 0))

    def anchor_for(self, conf: str):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "config.jsonc"
            p.write_text(conf)
            orig = bar.waybar_config
            bar.waybar_config = lambda: str(p)
            try:
                return bar.anchor_waybar()
            finally:
                bar.waybar_config = orig

    def test_waybar(self):
        self.assertEqual(self.anchor_for(SKEL.read_text()), ("top", 0, 0))               # the shipped bar
        self.assertEqual(self.anchor_for('{"position": "bottom", // a comment\n "margin": "0 8 6 8",}'),
                         ("bottom", 0, 8))
        self.assertEqual(self.anchor_for('{"margin": "6 8 4 8"}'), ("top", -4, 8))     # floating: up to the bar
        self.assertEqual(self.anchor_for('{"exclusive": false, "height": 28, "margin-top": 4}'), ("top", 32, 0))
        self.assertEqual(self.anchor_for('[{"position": "left", "margin": "10 0 0 0"}, {"position": "top"}]'),
                         ("left", 0, 10))
        self.assertEqual(self.anchor_for("not json"), ("top", 0, 0))

    def test_docked_bars(self):
        screen = {"x": 1280, "y": 0, "width": 1920, "height": 1080}
        self.assertEqual(bar.inset(screen, {"x": 1280, "y": 36, "width": 1920, "height": 1044}), ("top", 36, 0))
        self.assertEqual(bar.inset(screen, {"x": 1280, "y": 0, "width": 1920, "height": 1050}), ("bottom", 30, 0))
        self.assertEqual(bar.inset(screen, {"x": 1328, "y": 0, "width": 1872, "height": 1080}), ("left", 48, 0))
        self.assertIsNone(bar.inset(screen, dict(screen)))

    def test_no_desktop_is_the_top_left_corner(self):
        env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "I3SOCK", "DISPLAY")}
        r = subprocess.run([str(DESKTOP / "bin/veloguard-bar"), "anchor"], capture_output=True, text=True,
                           check=False, env=env)
        self.assertEqual((r.returncode, json.loads(r.stdout)), (0, {"edge": "top", "offset": 0, "start": 0}))

    def test_i3(self):
        wss = [{"focused": False, "output": "A", "rect": {}},
               {"focused": True, "output": "B", "rect": {"x": 1280, "y": 35, "width": 1920, "height": 1045}}]
        outs = [{"name": "A", "rect": {"x": 0, "y": 0, "width": 1280, "height": 800}},
                {"name": "B", "rect": {"x": 1280, "y": 0, "width": 1920, "height": 1080}}]
        orig = bar.run
        bar.run = lambda *cmd, **_: json.dumps(wss if cmd[-1] == "get_workspaces" else outs)
        try:
            self.assertEqual(bar.anchor_i3(), ("top", 35, 0))
        finally:
            bar.run = orig
        bar.run = lambda *cmd, **_: ""
        try:
            self.assertIsNone(bar.anchor_i3())                  # no i3 to ask
        finally:
            bar.run = orig

    def test_prints_json(self):
        orig = bar.anchor_waybar
        bar.anchor_waybar = lambda: ("bottom", -2, 6)
        out = io.StringIO()
        try:
            with mock.patch.dict(os.environ, {"WAYLAND_DISPLAY": "wayland-1"}), redirect_stdout(out):
                bar.anchor()
        finally:
            bar.anchor_waybar = orig
        self.assertEqual(json.loads(out.getvalue()), {"edge": "bottom", "offset": -2, "start": 6})


@unittest.skipIf(shutil.which("python3") is None, "needs python3")
class VoiceToggle(unittest.TestCase):
    """`veloguard-voice toggle` asks the desktop's pop-up: GNOME's extension
    over D-Bus, else Quickshell's IPC."""

    def run_toggle(self, de: str, qs_rc: int = 0):
        with tempfile.TemporaryDirectory() as d:
            b = Path(d) / "bin"
            b.mkdir()
            log = Path(d) / "calls"
            for name, body in (("qs", f'echo "qs $*" >> {log}; exit {qs_rc}'),
                               ("gdbus", f'echo "gdbus $*" >> {log}'),
                               ("veloguard-session", f'echo {de}')):
                (b / name).write_text(f"#!/bin/sh\n{body}\n")
                (b / name).chmod(0o755)
            env = {"PATH": f"{b}:/usr/bin:/bin", "HOME": d, "XDG_RUNTIME_DIR": d}
            r = subprocess.run(["python3", str(DESKTOP / "bin/veloguard-voice"), "toggle"], capture_output=True,
                               text=True, env=env, timeout=30, check=False)
            return r, (log.read_text() if log.exists() else "")

    def test_quickshell(self):
        r, calls = self.run_toggle("hyprland")
        self.assertEqual((r.returncode, calls), (0, "qs -c veloguard ipc call voice toggle\n"), r.stderr)

    def test_gnome(self):
        r, calls = self.run_toggle("gnome")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("--method io.veloguard.Shell.VoiceToggle", calls)

    def test_no_popup_and_no_listener(self):
        r, _ = self.run_toggle("hyprland", qs_rc=1)
        self.assertEqual(r.returncode, 1)
        self.assertIn("veloguard-voice on", r.stderr)


if __name__ == "__main__":
    unittest.main()
