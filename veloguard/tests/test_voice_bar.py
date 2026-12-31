"""The "Hey Guard" card hangs from the bar on every rice: a Hey Guard button
right after the guard's shield on each bar, `veloguard-voice toggle` behind
it, and `veloguard-bar anchor` telling the card where the bar is. stdlib
unittest, no root, no display needed.

    cd veloguard && python3 -m unittest tests.test_voice_bar -v
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from tests.programs import program

REPO = Path(__file__).resolve().parents[2]
DESKTOP = REPO / "desktop"
QML = REPO / "iso/airootfs/etc/xdg/quickshell/veloguard/VoicePopup.qml"
GNOME = DESKTOP / "defaults/gnome/veloguard@veloguardos/extension.js"


def jsonc(text: str):
    """Waybar's config: JSON with // and /* */ comments (and trailing commas)."""
    text = re.sub(r'("(?:\\.|[^"\\])*")|//[^\n]*|/\*.*?\*/', lambda m: m.group(1) or "", text, flags=re.S)
    return json.loads(re.sub(r",(\s*[}\]])", r"\1", text))


SKEL = DESKTOP / "skel/.config/waybar/config.jsonc"
WAYBARS = {"hyprland": SKEL, "niri": DESKTOP / "defaults/waybar/niri.jsonc",
           "cosmic": DESKTOP / "defaults/waybar/cosmic.jsonc"}


class TheButtonIsOnEveryBar(unittest.TestCase):
    def test_waybar_right_after_the_shield(self):
        for desktop, path in WAYBARS.items():
            left = jsonc(path.read_text())["modules-left"]
            self.assertEqual(left[:2], ["custom/veloguard", "custom/voice"], desktop)

    def test_waybar_module_toggles_and_sets_up(self):
        mod = jsonc(SKEL.read_text())["custom/voice"]
        self.assertEqual((mod["on-click"], mod["on-click-right"]), ("veloguard-voice toggle", "veloguard-voice setup"))
        # niri and COSMIC fill it in from modules.jsonc for a config.jsonc made
        # before it existed — the same definition
        shared = jsonc((DESKTOP / "defaults/waybar/modules.jsonc").read_text())["custom/voice"]
        self.assertEqual(shared, mod)
        for desktop in ("niri", "cosmic"):
            inc = jsonc(WAYBARS[desktop].read_text())["include"]
            self.assertEqual(inc, ["~/.config/waybar/config.jsonc",
                                   "/usr/share/veloguard/desktop/waybar/modules.jsonc"], desktop)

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
        r = subprocess.run([program("veloguard-bar"), "voice", "--genmon"],
                           capture_output=True, text=True, check=False, env={**os.environ, "HOME": "/nonexistent"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("<txtclick>veloguard-voice toggle</txtclick>", r.stdout)

    def test_no_tooltip_over_the_card(self):
        # The card comes out right under this button: a tooltip (the pointer
        # is still on the button after the click) would sit on its seam and
        # its ✕. Waybar's and genmon's tooltips both stack above it.
        for path in (SKEL, DESKTOP / "defaults/waybar/modules.jsonc"):
            mod = jsonc(path.read_text())["custom/voice"]
            self.assertIs(mod.get("tooltip"), False, path)
            self.assertNotIn("tooltip-format", mod, path)
        r = subprocess.run([program("veloguard-bar"), "voice", "--genmon"],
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
        self.assertIn('match = { namespace = "^veloguard-(voice|sound)$" }, no_anim = true', lua)

    def test_picom_neither_fades_nor_dims_the_card(self):
        # i3: picom faded every window in as it mapped (the card's first
        # ~200 ms out of the bar), and the card — never focused, by design —
        # always got inactive-opacity 0.80 on top of its own 0.93
        conf = (DESKTOP / "defaults/picom/picom.conf").read_text()
        rules = conf.split("opacity-rule = [", 1)[1].split("];", 1)[0]
        fades = conf.split("fade-exclude = [", 1)[1].split("];", 1)[0]
        for card, qml in (("voice", QML), ("sound", QML.with_name("SoundPopup.qml"))):
            self.assertIn(f"\"100:name = 'VeloGuard {card}'\"", rules)
            self.assertIn(f"\"name = 'VeloGuard {card}'\"", fades)
            self.assertIn(f'title: "VeloGuard {card}"', qml.read_text())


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
    """Where the bar is (margins and docks are unit-tested in rust/tools)."""

    def anchor(self, conf: str | None = None, stubs: dict | None = None, **env):
        with tempfile.TemporaryDirectory() as d:
            if conf is not None:
                p = Path(d) / ".config/waybar/config.jsonc"
                p.parent.mkdir(parents=True)
                p.write_text(conf)
            for name, body in (stubs or {}).items():
                (Path(d) / name).write_text(f"#!/bin/sh\n{body}\n")
                (Path(d) / name).chmod(0o755)
            r = subprocess.run([program("veloguard-bar"), "anchor"], capture_output=True, text=True, check=False,
                               timeout=20, env={"PATH": f"{d}:/usr/bin:/bin", "HOME": d, **env})
            a = json.loads(r.stdout)
            self.assertEqual((r.returncode, set(a)), (0, {"edge", "offset", "start"}))
            return a["edge"], a["offset"], a["start"]

    def test_waybar(self):
        at = lambda conf: self.anchor(conf, WAYLAND_DISPLAY="wayland-1")
        self.assertEqual(at(SKEL.read_text()), ("top", 0, 0))               # the shipped bar
        self.assertEqual(at('{"position": "bottom", // a comment\n "margin": "0 8 6 8",}'), ("bottom", 0, 8))
        self.assertEqual(at('{"margin": "6 8 4 8"}'), ("top", -4, 8))     # floating: up to the bar
        self.assertEqual(at('{"exclusive": false, "height": 28, "margin-top": 4}'), ("top", 32, 0))
        self.assertEqual(at('[{"position": "left", "margin": "10 0 0 0"}, {"position": "top"}]'), ("left", 0, 10))
        self.assertEqual(at("not json"), ("top", 0, 0))

    def test_no_desktop_is_the_top_left_corner(self):
        self.assertEqual(self.anchor(), ("top", 0, 0))

    def test_i3(self):
        wss = [{"focused": False, "output": "A", "rect": {}},
               {"focused": True, "output": "B", "rect": {"x": 1280, "y": 35, "width": 1920, "height": 1045}}]
        outs = [{"name": "A", "rect": {"x": 0, "y": 0, "width": 1280, "height": 800}},
                {"name": "B", "rect": {"x": 1280, "y": 0, "width": 1920, "height": 1080}}]
        i3 = f"case \"$*\" in *get_workspaces) echo '{json.dumps(wss)}';; *) echo '{json.dumps(outs)}';; esac"
        self.assertEqual(self.anchor(stubs={"i3-msg": i3}, I3SOCK="x"), ("top", 35, 0))
        self.assertEqual(self.anchor(stubs={"i3-msg": "exit 1"}, I3SOCK="x"), ("top", 0, 0))      # no i3 to ask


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
            r = subprocess.run([program("veloguard-voice"), "toggle"], capture_output=True,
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
