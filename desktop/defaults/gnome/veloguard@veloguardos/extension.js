// VeloGuardOS on GNOME — the VeloGuard top-bar buttons, the GNOME way:
//
//   top bar   the guard (its colour is the guard's state; the menu: VPN
//             providers, trust this network, AI agents, Bulgarian Mode,
//             guard status) and the AI plan usage (a menu of every plan)
//   quick settings  VPN (with its providers), Trusted network, Bulgarian Mode,
//             Hey Guard (its menu: ask now, Voice ID)
//   Hey Guard the voice pop-up: a button next to the guard's, and the card
//             that hangs from the top bar there — it slides out from under
//             the bar and back in, as on the other desktops' bars (Quickshell,
//             VoicePopup.qml)
//   sound     a banner when the sound moves to another device (a TV, earbuds):
//             where it plays now, with the other outputs as buttons
//   restart dialog  "Update VeloGuardOS on restart" when a kernel is staged
//   D-Bus     io.veloguard.Shell at /io/veloguard/Shell, so VeloGuard's keys
//             (and veloguard-quickpanel / veloguard-session) can open these
//
// GNOME's own top bar already has the rest of the buttons: clock + calendar
// + notifications, Wi-Fi, Bluetooth, volume, brightness, power profile,
// battery, keyboard layout, screenshot, lock and power (the tray comes from
// the AppIndicator extension VeloGuardOS enables alongside this one).
//
// Every action goes through the same helpers the other desktops use
// (veloguard-guard-menu do …, veloguard-agent, veloguard-vpn), which keep
// their polkit rules. State comes from `veloguard-bar panel-state`.
import GObject from 'gi://GObject';
import GLib from 'gi://GLib';
import Gio from 'gi://Gio';
import St from 'gi://St';
import Clutter from 'gi://Clutter';
import Graphene from 'gi://Graphene';
import Cairo from 'cairo';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as MessageTray from 'resource:///org/gnome/shell/ui/messageTray.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import {QuickToggle, QuickMenuToggle, SystemIndicator} from 'resource:///org/gnome/shell/ui/quickSettings.js';
import * as EndSessionDialog from 'resource:///org/gnome/shell/ui/endSessionDialog.js';
import {CheckBox} from 'resource:///org/gnome/shell/ui/checkBox.js';

const PENDING = '/var/lib/veloguard/staged-kernel/pending.json';
const ARM = ['pkexec', '/usr/local/bin/veloguard-arm-offline-update'];
const PROVIDERS = [['Proton VPN', 'proton']];   // the one provider app VeloGuard supports

const DBUS_IFACE = `
<node>
  <interface name="io.veloguard.Shell">
    <method name="ShowGuardMenu"/>
    <method name="ShowVpnMenu"/>
    <method name="ShowQuickSettings"/>
    <method name="ShowUsage"/>
    <method name="ShowNotifications"/>
    <method name="Screenshot"/>
    <method name="VoiceAsk"/>
    <method name="VoiceToggle"/>
    <method name="ShowVoiceSetup"/>
  </interface>
</node>`;

// Run a command line through bash (so PATH resolves), detached.
function sh(cmd) {
    try {
        GLib.spawn_command_line_async(`/bin/bash -lc ${GLib.shell_quote(cmd)}`);
    } catch (e) {
        logError(e, 'veloguard');
    }
}

// Run argv and hand its stdout to cb (null on failure).
function capture(argv, cb) {
    try {
        const p = Gio.Subprocess.new(argv,
            Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE);
        p.communicate_utf8_async(null, null, (proc, res) => {
            try {
                const [, out] = proc.communicate_utf8_finish(res);
                cb(out ?? '');
            } catch (_e) {
                cb(null);
            }
        });
    } catch (_e) {
        cb(null);
    }
}

// One shared state, refreshed every few seconds; every widget listens.
const State = GObject.registerClass({
    Signals: {'changed': {}},
}, class State extends GObject.Object {
    _init() {
        super._init();
        this.vpn = false;
        this.trusted = false;
        this.onNetwork = false;
        this.network = '';
        this.guardText = '🛡';
        this.guardClass = 'ok';
        this.usage = '';
        this.usageHigh = false;
        this._timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 5, () => {
            this.refresh();
            return GLib.SOURCE_CONTINUE;
        });
        this.refresh();
    }

    refresh() {
        capture(['veloguard-bar', 'panel-state'], out => {
            if (!out)
                return;
            try {
                Object.assign(this, JSON.parse(out));
                this.emit('changed');
            } catch (_e) {}
        });
    }

    soon() {
        GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 3, () => {
            this.refresh();
            return GLib.SOURCE_REMOVE;
        });
    }

    destroy() {
        if (this._timer)
            GLib.source_remove(this._timer);
        this._timer = 0;
    }
});

// ── the guard: top-bar button + menu ────────────────────────────────────
const GuardButton = GObject.registerClass(
class GuardButton extends PanelMenu.Button {
    _init(state) {
        super._init(0.0, 'VeloGuard');
        this._state = state;
        this._icon = new St.Icon({icon_name: 'security-high-symbolic', style_class: 'system-status-icon'});
        this._label = new St.Label({text: '', y_align: Clutter.ActorAlign.CENTER, style_class: 'veloguard-guard-label'});
        const box = new St.BoxLayout({style_class: 'panel-status-menu-box'});
        box.add_child(this._icon);
        box.add_child(this._label);
        this.add_child(box);

        this._status = new PopupMenu.PopupMenuItem('', {reactive: false});
        this.menu.addMenuItem(this._status);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        this._vpn = new PopupMenu.PopupSubMenuMenuItem('VPN', true);
        this._vpn.icon.icon_name = 'network-vpn-symbolic';
        for (const [label, name] of PROVIDERS)
            this._vpn.menu.addAction(`Connect: ${label}`, () => this._do(`vpn-connect ${name}`));
        this._vpn.menu.addAction('Disconnect VPN', () => this._do('vpn-off'));
        this._vpn.menu.addAction('Import a WireGuard config…', () => this._do('vpn-import'));
        this._vpn.menu.addAction('Tor fallback', () => this._do('tor'));
        this.menu.addMenuItem(this._vpn);

        this._trust = this.menu.addAction('Trust this network', () => this._do('trust-toggle'));
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this.menu.addAction('AI agent…', () => sh('veloguard-agent'));
        this.menu.addAction('Switch AI agent…', () => sh('veloguard-agent pick'));
        this.menu.addAction('Ask an AI agent about an error…', () => sh('veloguard-agent ask'));
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this.menu.addAction('Toggle Bulgarian Mode', () => this._do('bgmode'));
        this.menu.addAction('Guard status', () => this._do('status'));

        this.menu.connect('open-state-changed', (_m, open) => {
            if (open)
                this._state.refresh();
        });
        this._sig = state.connect('changed', () => this._sync());
        this._sync();
    }

    _do(action) {
        sh(`veloguard-guard-menu do ${action}`);
        this._state.soon();
    }

    _sync() {
        const s = this._state;
        const cls = s.guardClass;
        // the guard's colour: green VPN up, amber untrusted / update, red alert / root grant
        const colour = {'vpn-up': '#7ee0a8', 'untrusted': '#f2c66d', 'update': '#f2c66d',
            'alert': '#f26d7d', 'grant': '#f26d7d'}[cls] ?? null;
        this._icon.style = colour ? `color: ${colour};` : '';
        this._icon.icon_name = cls === 'untrusted' || cls === 'alert' || cls === 'grant'
            ? 'security-low-symbolic' : 'security-high-symbolic';
        this._label.text = cls === 'grant' ? ' root' : cls === 'update' ? ' ⬆' : '';
        const net = !s.onNetwork ? 'not connected'
            : `${s.network} (${s.trusted ? 'trusted' : 'untrusted'})`;
        this._status.label.text = `VPN: ${s.vpn ? 'on' : 'off'}  ·  Network: ${net}`;
        this._trust.label.text = !s.onNetwork ? 'Trust this network (not connected)'
            : s.trusted ? 'Untrust this network' : 'Trust this network';
    }

    openVpn() {
        this.menu.open();
        this._vpn.setSubmenuShown(true);
    }

    destroy() {
        if (this._sig)
            this._state.disconnect(this._sig);
        this._sig = 0;
        super.destroy();
    }
});

// ── AI plan usage: top-bar button + one menu row per plan window ─────────
const UsageButton = GObject.registerClass(
class UsageButton extends PanelMenu.Button {
    _init(state) {
        super._init(0.0, 'VeloGuard AI usage');
        this._state = state;
        this._label = new St.Label({text: 'AI', y_align: Clutter.ActorAlign.CENTER});
        this.add_child(this._label);
        // Never empty: GNOME's PopupMenu.open() refuses an empty menu, so a
        // menu filled only on opening never opened (click and Super+U alike)
        this._build(null);
        this.menu.connect('open-state-changed', (_m, open) => {
            if (open)
                this._fill();
        });
        this._sig = state.connect('changed', () => this._sync());
        this._sync();
    }

    _sync() {
        this._label.text = this._state.usage ? `AI ${this._state.usage}` : 'AI';
        this._label.style = this._state.usageHigh ? 'color: #f2c66d;' : '';
    }

    _fill() {
        this._build(null);
        capture(['veloguard-ai-usage', '--plans'], out => {
            let plans = [];
            try {
                plans = JSON.parse(out ?? '[]');
            } catch (_e) {}
            this._build(plans);
        });
    }

    // plans: null while reading, else the parsed `veloguard-ai-usage --plans`
    _build(plans) {
        this.menu.removeAll();
        if (plans === null)
            this.menu.addMenuItem(new PopupMenu.PopupMenuItem('Reading your plans…', {reactive: false}));
        else if (!plans.length)
            this.menu.addMenuItem(new PopupMenu.PopupMenuItem('No AI plan usage yet', {reactive: false}));
        for (const p of plans ?? []) {
            const head = new PopupMenu.PopupMenuItem(`${p.label}${p.current ? '  ·  in use' : ''}`, {reactive: false});
            head.label.style = 'font-weight: bold;';
            this.menu.addMenuItem(head);
            if (!p.windows?.length && p.note)
                this.menu.addMenuItem(new PopupMenu.PopupMenuItem(p.note, {reactive: false}));
            for (const w of p.windows ?? []) {
                const pct = w.percent === null ? null : Math.min(100, Math.round(w.percent));
                const filled = pct === null ? 0 : Math.round(pct / 10);
                const bar = '▰'.repeat(filled) + '▱'.repeat(10 - filled);
                const line = `${w.name}   ${bar}  ${pct === null ? '?' : `${pct}%`}${w.resets_text ? `   ${w.resets_text}` : ''}`;
                const row = new PopupMenu.PopupMenuItem(line, {reactive: false});
                if (pct !== null && pct >= 90)
                    row.label.style = 'color: #f26d7d;';
                this.menu.addMenuItem(row);
            }
        }
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this.menu.addAction('Open your AI agent', () => sh('veloguard-agent'));
    }

    destroy() {
        if (this._sig)
            this._state.disconnect(this._sig);
        this._sig = 0;
        super.destroy();
    }
});

// ── quick settings: VPN, Trusted network, Bulgarian Mode ─────────────────
const VpnToggle = GObject.registerClass(
class VpnToggle extends QuickMenuToggle {
    _init(state) {
        super._init({title: 'VPN', iconName: 'network-vpn-symbolic', toggleMode: false});
        this._state = state;
        this.menu.setHeader('network-vpn-symbolic', 'VeloGuard VPN');
        for (const [label, name] of PROVIDERS)
            this.menu.addAction(`Connect: ${label}`, () => this._do(`vpn-connect ${name}`));
        this.menu.addAction('Disconnect VPN', () => this._do('vpn-off'));
        this.menu.addAction('Import a WireGuard config…', () => this._do('vpn-import'));
        this.menu.addAction('Tor fallback', () => this._do('tor'));
        this.connect('clicked', () => {
            if (this._state.vpn)
                sh('pkexec veloguard-vpn disconnect');
            else
                sh('pkexec veloguard-vpn connect');
            this._state.soon();
        });
        this._sig = state.connect('changed', () => this._sync());
        this._sync();
    }

    _do(action) {
        sh(`veloguard-guard-menu do ${action}`);
        this._state.soon();
    }

    _sync() {
        this.checked = this._state.vpn;
        this.subtitle = this._state.vpn ? 'On' : null;
    }

    destroy() {
        if (this._sig)
            this._state.disconnect(this._sig);
        this._sig = 0;
        super.destroy();
    }
});

const TrustToggle = GObject.registerClass(
class TrustToggle extends QuickToggle {
    _init(state) {
        super._init({title: 'Trusted', iconName: 'security-medium-symbolic', toggleMode: false});
        this._state = state;
        this.connect('clicked', () => {
            if (!this._state.onNetwork)
                return;
            sh('veloguard-guard-menu do trust-toggle');
            this._state.soon();
        });
        this._sig = state.connect('changed', () => this._sync());
        this._sync();
    }

    _sync() {
        const s = this._state;
        this.checked = s.onNetwork && s.trusted;
        this.subtitle = s.onNetwork ? s.network : 'Not connected';
        this.title = !s.onNetwork ? 'Network' : s.trusted ? 'Trusted' : 'Untrusted';
    }

    destroy() {
        if (this._sig)
            this._state.disconnect(this._sig);
        this._sig = 0;
        super.destroy();
    }
});

const BgToggle = GObject.registerClass(
class BgToggle extends QuickToggle {
    _init() {
        super._init({title: 'Bulgarian Mode', iconName: 'folder-music-symbolic', toggleMode: true});
        this._pidfile = `${GLib.get_user_runtime_dir()}/veloguard-bgmode/wall.pid`;
        this.connect('clicked', () => {
            sh('veloguard-guard-menu do bgmode');
            GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 2, () => {
                this._sync();
                return GLib.SOURCE_REMOVE;
            });
        });
        this._timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 5, () => {
            this._sync();
            return GLib.SOURCE_CONTINUE;
        });
        this._sync();
    }

    _sync() {
        this.checked = GLib.file_test(this._pidfile, GLib.FileTest.EXISTS);
    }

    destroy() {
        if (this._timer)
            GLib.source_remove(this._timer);
        this._timer = 0;
        super.destroy();
    }
});

const Indicator = GObject.registerClass(
class Indicator extends SystemIndicator {
    _init(state, voice) {
        super._init();
        this.quickSettingsItems.push(new VpnToggle(state), new TrustToggle(state), new BgToggle(),
            new VoiceToggle(voice));
    }

    destroy() {
        this.quickSettingsItems.forEach(i => i.destroy());
        super.destroy();
    }
});

// ── "Hey Guard": the voice pop-up, hanging from the top bar ──────────────
// The same card the Quickshell shell draws on the other desktops
// (VoicePopup.qml), here sliding out from under GNOME's top bar: the guard's halo listens (it
// follows your voice), thinks, answers in a sentence or three; and it walks
// you through Voice ID. Events come from `veloguard-voice stream` (quiet while
// voice is off); the buttons answer with `veloguard-voice send …`.
const GLYPH = {
    shield: '\u{F0483}', check: '\u{F012C}', close: '\u{F0156}', mic: '\u{F036C}',
    robot: '\u{F06A9}', finger: '\u{F0237}',
};
const TINT = {accent: [107, 155, 255], good: [126, 224, 168], bad: [242, 109, 125]};
const HINTS = ['Is this network safe?', "What's my VPN status?", 'Check my firewall',
    "What's using my network?", 'Should I trust this Wi-Fi?'];

function voiceRun(...args) {
    try {
        Gio.Subprocess.new(['veloguard-voice', ...args],
            Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_SILENCE);
    } catch (e) {
        logError(e, 'veloguard voice');
    }
}

// room around the card for its shadow (its holder clips at the top bar)
const SHADOW = 28;

// The card's chrome: its holder above all windows (the holder is only room
// for the shadow), the card tracked in it. Up to GNOME 48 the chrome also
// makes the X11 input region, where only the card may take clicks; newer
// GNOMEs are Wayland only (a click goes to the reactive actor under it) and
// their layout manager rejects that parameter — after putting the holder on
// the stage. Then it's put there again, without it.
function addCardChrome(layout, holder, card) {
    try {
        layout.addTopChrome(holder, {affectsInputRegion: false});
    } catch (e) {
        if (!String(e?.message).includes('affectsInputRegion'))
            throw e;
        holder.get_parent()?.remove_child(holder);
        layout.addTopChrome(holder);
        layout.trackChrome(card);
        return;
    }
    layout.trackChrome(card, {affectsInputRegion: true});
}

// A vertical St.BoxLayout: `orientation` on GNOME 48+, `vertical` before it
// (GNOME 51 dropped `vertical`).
const VERTICAL = (() => {
    try {
        new St.BoxLayout({orientation: Clutter.Orientation.VERTICAL}).destroy();
        return {orientation: Clutter.Orientation.VERTICAL};
    } catch (_e) {
        return {vertical: true};
    }
})();

const rgba = (c, a) => `rgba(${c[0]}, ${c[1]}, ${c[2]}, ${a})`;
// small caps-style labels, letter-spaced with thin spaces: St sizes a label
// without its CSS letter-spacing, and then cuts it short ("VELOGUA…")
const spaced = t => [...t].join('\u2009');
const hex = c => `#${c.map(x => x.toString(16).padStart(2, '0')).join('')}`;

// The guard's halo: Cortana's ring, in VeloGuard's colours.
const Halo = GObject.registerClass(
class Halo extends St.Widget {
    _init(size) {
        super._init({layout_manager: new Clutter.BinLayout(), width: size, height: size});
        this._size = size;
        this._mode = '';
        this._level = 0;
        const centred = (w, extra = {}) => ({
            width: w, height: w, x_align: Clutter.ActorAlign.CENTER, y_align: Clutter.ActorAlign.CENTER,
            pivot_point: new Graphene.Point({x: 0.5, y: 0.5}), ...extra,
        });
        this._ringW = Math.round(size * 0.62);
        this._bw = Math.max(2, Math.round(size * 0.045));
        this._aura = new St.Widget(centred(size));
        this._glow = new St.Widget(centred(Math.round(size * 0.84)));
        this._ring = new St.Widget(centred(this._ringW));
        this._arcs = new St.DrawingArea(centred(this._ringW + 2, {visible: false}));
        this._arcs.connect('repaint', a => this._paintArcs(a));
        this._glyph = new St.Label({
            style_class: 'vg-voice-icon',
            x_align: Clutter.ActorAlign.CENTER, y_align: Clutter.ActorAlign.CENTER,
        });
        for (const a of [this._aura, this._glow, this._ring, this._arcs, this._glyph])
            this.add_child(a);
        this.setMode('still');
    }

    get tint() {
        if (this._mode === 'error')
            return TINT.bad;
        return this._mode === 'done' || this._mode === 'flash' ? TINT.good : TINT.accent;
    }

    setMode(mode) {
        if (mode === this._mode)
            return;
        this._mode = mode;
        const t = this.tint, s = this._size, dim = mode === 'dim', still = mode === 'still';
        const r = n => Math.round(n / 2);
        this._aura.style = `border: 1px solid ${rgba(t, 0.38)}; border-radius: ${r(s)}px;`;
        this._aura.opacity = dim || still ? 115 : 255;
        this._ring.style = `border: ${this._bw}px solid ${hex(t)}; border-radius: ${r(this._ringW)}px;`;
        this._ring.opacity = dim ? 128 : 255;
        this._ring.visible = mode !== 'thinking';
        this._arcs.visible = mode === 'thinking';
        this._glyph.text = mode === 'done' ? GLYPH.check : GLYPH.shield;
        this._glyph.style = `font-size: ${Math.round(s * 0.26)}px; color: ${hex(t)};`;
        this._glyph.opacity = dim ? 140 : 242;
        this._arcs.queue_repaint();
        this._paintGlow();
        this._animate();
    }

    setLevel(v) {
        this._level = this._mode === 'listening' ? Math.min(1, v * 1.5) : 0;
        this._paintGlow(120);
    }

    _paintGlow(duration = 160) {
        const t = this.tint, lv = this._level, w = Math.round(this._size * 0.84);
        const a = this._mode === 'dim' ? 0.05 : 0.10 + 0.24 * lv;
        this._glow.style = `background-color: ${rgba(t, a.toFixed(3))}; border-radius: ${Math.round(w / 2)}px;`;
        const sc = 0.8 + 0.32 * lv + (this._mode === 'flash' || this._mode === 'done' ? 0.14 : 0);
        this._glow.ease({scale_x: sc, scale_y: sc, duration, mode: Clutter.AnimationMode.EASE_OUT_QUAD});
    }

    _paintArcs(area) {
        const cr = area.get_context();
        const [w, h] = area.get_surface_size();
        const t = this.tint;
        cr.setSourceRGBA(t[0] / 255, t[1] / 255, t[2] / 255, 1);
        cr.setLineWidth(this._bw);
        cr.setLineCap(Cairo.LineCap.ROUND);
        const rad = w / 2 - this._bw / 2 - 1;
        for (const a0 of [0, Math.PI]) {
            cr.newSubPath();
            cr.arc(w / 2, h / 2, rad, a0, a0 + Math.PI * 0.62);
            cr.stroke();
        }
        cr.$dispose();
    }

    // listening / thinking / speaking move; the rest stand still
    _animate() {
        this.stop();
        const m = this._mode, AM = Clutter.AnimationMode;
        if (!this.mapped && !this._starting)
            return;
        if (m === 'listening' || m === 'thinking' || m === 'speaking') {
            this._aura.set_scale(0.9, 0.9);
            this._aura.ease({scale_x: 1, scale_y: 1, duration: 1100, mode: AM.EASE_IN_OUT_SINE,
                repeatCount: -1, autoReverse: true});
        }
        if (m === 'thinking') {
            this._arcs.rotation_angle_z = 0;
            this._arcs.ease({rotation_angle_z: 360, duration: 1050, mode: AM.LINEAR, repeatCount: -1});
        }
        if (m === 'speaking') {     // Cortana's bounce
            this._ring.ease({scale_x: 1.08, scale_y: 1.08, duration: 240, mode: AM.EASE_OUT_QUAD,
                repeatCount: -1, autoReverse: true});
        }
    }

    start() {
        this._starting = true;
        this._animate();
        this._starting = false;
    }

    stop() {
        this._aura.remove_all_transitions();
        this._arcs.remove_all_transitions();
        this._ring.remove_all_transitions();
        this._aura.set_scale(0.96, 0.96);
        this._ring.set_scale(1, 1);
    }
});

const VoicePopup = GObject.registerClass({
    Signals: {'changed': {}},
}, class VoicePopup extends St.BoxLayout {
    _init() {
        super._init({style_class: 'vg-voice', ...VERTICAL, reactive: true, track_hover: true});
        // what the daemon told us
        this.online = false;
        this.starting = false;
        this.wake = 'hey guard';
        this.voiceid = false;
        this.brain = '';
        this.steps = 5;
        // what the card shows
        this.view = 'hidden';
        this._face = 'hidden';               // what the card shows: kept while it goes back in
        Object.assign(this, {level: 0, verified: false, speaking: false, heard: '', answer: '',
            answerBrain: '', note: '', noteSub: '', noteAsk: true, step: 0, stepsDone: 0, prompt: '',
            retry: '', flash: false, pending: '', asked: 0});
        this._reading = false;
        this._timers = {};
        this._build();
        // The card hangs from the top bar: a holder whose top edge is the
        // bar's bottom edge clips it, so whatever of it is still "in the bar"
        // isn't drawn — it slides out from under the bar and back in, never
        // out of thin air. The holder is only room for the card's shadow; the
        // card alone takes clicks.
        this._anchor = null;
        this._tuck = 0;
        this._holder = new St.Widget({clip_to_allocation: true, visible: false});
        this._holder.add_child(this);
        addCardChrome(Main.layoutManager, this._holder, this);
        this._monitorsId = Main.layoutManager.connect('monitors-changed', () => this._place());
        // it grows as it fills: the holder follows (after this allocation —
        // resizing the holder during it would ask for another one)
        this.connect('notify::height', () => this._later('place', 0, () => this._place()));
        this._stream();
    }

    get phrase() {
        return this.wake.replace(/\b\w/g, c => c.toUpperCase());
    }

    get live() {
        return ['listening', 'thinking', 'enroll'].includes(this.view);
    }

    get out() {
        return this._holder?.visible ?? false;
    }

    // the panel button it hangs under (the guard's)
    anchorTo(actor) {
        this._anchor = actor;
    }

    // ── building the card ───────────────────────────────────────────────
    _build() {
        const label = (style, props = {}) => {
            const l = new St.Label({style_class: style, x_expand: true, ...props});
            l.clutter_text.line_wrap = true;
            l.clutter_text.ellipsize = 0;   // Pango.EllipsizeMode.NONE
            return l;
        };
        const button = (text, primary, onClick) => {
            const b = new St.Button({label: text, can_focus: true,
                style_class: `vg-voice-btn${primary ? ' vg-voice-btn-primary' : ''}`});
            b.connect('clicked', onClick);
            return b;
        };
        this.add_child(new St.Widget({style_class: 'vg-voice-strip', x_expand: true}));
        const body = new St.BoxLayout({style_class: 'vg-voice-body', ...VERTICAL, x_expand: true});
        this.add_child(body);

        // header
        const header = new St.BoxLayout({style_class: 'vg-voice-header', x_expand: true});
        header.add_child(new St.Label({text: spaced('VELOGUARD'), style_class: 'vg-voice-brand',
            y_align: Clutter.ActorAlign.CENTER}));
        this._brandId = new St.Label({text: spaced('VOICE ID'), style_class: 'vg-voice-brand vg-voice-brand-accent',
            y_align: Clutter.ActorAlign.CENTER});
        header.add_child(this._brandId);
        header.add_child(new St.Widget({x_expand: true}));
        this._verifiedChip = new St.Label({text: `${GLYPH.finger}  Voice ID`,
            style_class: 'vg-voice-verified vg-voice-icon', y_align: Clutter.ActorAlign.CENTER});
        header.add_child(this._verifiedChip);
        this._dots = new St.BoxLayout({style_class: 'vg-voice-dots', y_align: Clutter.ActorAlign.CENTER});
        header.add_child(this._dots);
        const close = new St.Button({style_class: 'vg-voice-close vg-voice-icon', label: GLYPH.close,
            y_align: Clutter.ActorAlign.CENTER});
        close.connect('clicked', () => this.putAway());
        header.add_child(close);
        body.add_child(header);

        // listening, thinking, Voice ID, notes
        this._hero = new St.BoxLayout({style_class: 'vg-voice-hero', ...VERTICAL, x_expand: true});
        this._bigHalo = new Halo(112);
        this._bigHalo.add_style_class_name('vg-voice-halo-big');
        this._bigHalo.x_align = Clutter.ActorAlign.CENTER;
        this._hero.add_child(this._bigHalo);
        this._title = label('vg-voice-title');
        this._sub = label('vg-voice-sub');
        this._retryLabel = label('vg-voice-retry');
        this._hero.add_child(this._title);
        this._hero.add_child(this._sub);
        this._hero.add_child(this._retryLabel);
        this._buttons = new St.BoxLayout({style_class: 'vg-voice-buttons', x_align: Clutter.ActorAlign.CENTER});
        this._b = {
            askAgain: button(`${GLYPH.mic}  Ask again`, true, () => this.ask()),
            close: button('Close', false, () => this.hide_()),
            tryAgain: button('Try again', true, () => this.ask()),
            notNow: button('Not now', false, () => {
                this.pending = '';
                this.hide_();
            }),
            turnOn: button('Turn on', true, () => this.turnOn()),
            start: button('Start', true, () => this.startEnroll()),
            forget: button('Forget my voice', false, () => this.forget()),
            again: button('Set up again', true, () => this.startEnroll()),
            cancel: button('Cancel', false, () => {
                this.send('cancel');
                this.hide_();
            }),
            closeFail: button('Close', false, () => this.hide_()),
            retryEnroll: button('Try again', true, () => this.startEnroll()),
            done: button('Done', true, () => this.hide_()),
        };
        this._b.askAgain.add_style_class_name('vg-voice-icon');
        for (const b of Object.values(this._b))
            this._buttons.add_child(b);
        this._hero.add_child(this._buttons);
        body.add_child(this._hero);

        // the answer
        this._answerBox = new St.BoxLayout({style_class: 'vg-voice-answer', ...VERTICAL, x_expand: true});
        const asked = new St.BoxLayout({style_class: 'vg-voice-asked', x_expand: true});
        this._smallHalo = new Halo(46);
        asked.add_child(this._smallHalo);
        const askedCol = new St.BoxLayout({...VERTICAL, x_expand: true, y_align: Clutter.ActorAlign.CENTER});
        askedCol.add_child(new St.Label({text: spaced('YOU ASKED'), style_class: 'vg-voice-asked-label'}));
        this._heardLabel = label('vg-voice-heard');
        askedCol.add_child(this._heardLabel);
        asked.add_child(askedCol);
        this._answerBox.add_child(asked);
        this._answerLabel = label('vg-voice-text');
        this._answerBox.add_child(this._answerLabel);
        const footer = new St.BoxLayout({style_class: 'vg-voice-footer', x_expand: true});
        const chip = new St.BoxLayout({style_class: 'vg-voice-chip', y_align: Clutter.ActorAlign.CENTER});
        chip.add_child(new St.Widget({style_class: 'vg-voice-chip-dot', y_align: Clutter.ActorAlign.CENTER}));
        this._brainLabel = new St.Label({style_class: 'vg-voice-chip-label', y_align: Clutter.ActorAlign.CENTER});
        chip.add_child(this._brainLabel);
        footer.add_child(chip);
        footer.add_child(new St.Widget({x_expand: true}));
        const mic = button(GLYPH.mic, false, () => this.ask());
        mic.add_style_class_name('vg-voice-btn-icon');
        mic.add_style_class_name('vg-voice-icon');
        footer.add_child(mic);
        const agent = button(`${GLYPH.robot}  Open agent`, false, () => this.openAgent());
        agent.add_style_class_name('vg-voice-icon');
        footer.add_child(agent);
        this._answerBox.add_child(footer);
        body.add_child(this._answerBox);

        // reading it (the pointer moves over it) holds the card up — a
        // pointer merely parked where it appeared doesn't
        this.connect('notify::hover', () => {
            if (this.hover) {
                this._origin = global.get_pointer().slice(0, 2);
            } else {
                this._origin = null;
                this._setReading(false);
            }
        });
        this.connect('motion-event', (_a, ev) => {
            const [x, y] = ev.get_coords();
            const o = this._origin;
            if (o && !this._reading && Math.abs(x - o[0]) + Math.abs(y - o[1]) > 6)
                this._setReading(true);
            return Clutter.EVENT_PROPAGATE;
        });
    }

    _setReading(on) {
        if (on === this._reading)
            return;
        this._reading = on;
        this._autoHide();
    }

    // ── the line to the daemon ──────────────────────────────────────────
    _stream() {
        this._cancel = new Gio.Cancellable();
        try {
            this._proc = Gio.Subprocess.new(['veloguard-voice', 'stream'],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE);
        } catch (e) {
            logError(e, 'veloguard voice stream');
            this._later('restream', 30000, () => this._stream());
            return;
        }
        const input = new Gio.DataInputStream({base_stream: this._proc.get_stdout_pipe(), close_base_stream: true});
        const next = () => {
            input.read_line_async(GLib.PRIORITY_DEFAULT, this._cancel, (stream, res) => {
                let line = null;
                try {
                    [line] = stream.read_line_finish_utf8(res);
                } catch (e) {
                    if (e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                        return;
                }
                if (line === null) {            // the helper ended: start it again
                    this._setOnline(false);
                    this._later('restream', 5000, () => this._stream());
                    return;
                }
                try {
                    this._event(JSON.parse(line));
                } catch (e) {
                    if (!(e instanceof SyntaxError))
                        logError(e, 'veloguard voice event');
                }
                next();
            });
        };
        next();
    }

    send(cmd) {
        if (!this.online)
            return false;
        voiceRun('send', cmd);
        return true;
    }

    _setOnline(on) {
        if (on === this.online)
            return;
        this.online = on;
        if (on)
            this.starting = false;
        this.emit('changed');
    }

    // ── what the buttons, the quick settings and D-Bus do ───────────────
    ask() {
        if (this.send('listen'))
            return;
        this.pending = 'ask';
        this._go('off');
    }

    setup() {
        if (this.online) {
            this._go(this.voiceid ? 'voiceid' : 'intro');
            return;
        }
        this.pending = 'setup';
        this._go('off');
    }

    dismiss() {
        this.send('close');
        this.hide_();
    }

    // the card's ✕, and the Hey Guard button while the card is out
    putAway() {
        if (this.view === 'enroll') {
            this.send('cancel');
            this.hide_();
        } else if (this.live || this.view === 'answer') {
            this.dismiss();
        } else {
            this.pending = '';
            this.hide_();
        }
    }

    toggle() {
        if (this.view !== 'hidden')
            this.putAway();
        else
            this.ask();
    }

    turnOn() {
        this.starting = true;
        this.emit('changed');
        this._go('starting');
        voiceRun('on');
    }

    turnOff() {
        this.pending = '';
        voiceRun('off');
    }

    startEnroll() {
        Object.assign(this, {step: 0, stepsDone: 0, retry: '', prompt: `Say “${this.phrase}”`});
        if (this.send('enroll')) {
            this._go('enroll');
        } else {
            this.pending = 'setup';
            this._go('off');
        }
    }

    forget() {
        this.send('forget');
        this.voiceid = false;
        this.emit('changed');
        Object.assign(this, {note: 'Your voiceprint is deleted',
            noteSub: 'Any voice wakes VeloGuard again. Set Voice ID up any time from quick settings.',
            noteAsk: false});
        this._go('note');
    }

    openAgent() {
        const q = this.heard;
        this.hide_();
        try {
            Gio.Subprocess.new(q ? ['veloguard-agent', 'ask', '--to', 'default', '--text', q] : ['veloguard-agent'],
                Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_SILENCE);
        } catch (e) {
            logError(e, 'veloguard agent');
        }
    }

    hide_() {
        this._go('hidden');
    }

    // ── what the daemon says ────────────────────────────────────────────
    _event(ev) {
        const t = ev.type;
        if (t === 'level') {
            this.level = ev.v || 0;
            if (this.view === 'listening' || this.view === 'enroll')
                this._bigHalo.setLevel(this.level);
            return;
        }
        if (!(t === 'state' && ev.state === 'offline') && !this.online) {
            this._setOnline(true);
            if (this.pending === 'ask') {
                this.pending = '';
                this.send('listen');
            }
        }
        if (t === 'config') {
            this.wake = ev.wake || this.wake;
            this.voiceid = !!ev.voiceid;
            this.brain = ev.brain || '';
            this.steps = ev.steps || 5;
            this.emit('changed');
            if (this.pending === 'setup') {
                this.pending = '';
                this._go(this.voiceid ? 'voiceid' : 'intro');
            }
        } else if (t === 'state') {
            this._state(ev);
        } else if (t === 'heard') {
            this.heard = ev.text || '';
            this._render();
        } else if (t === 'answer') {
            this.answer = ev.text || '';
            this.answerBrain = ev.brain || this.brain;
            this.speaking = false;
            this._go('answer');
        } else if (t === 'enroll') {
            this._enroll(ev);
        } else if (t === 'enrolled') {
            this.stepsDone = this.steps;
            this.voiceid = true;
            this.emit('changed');
            this._go('enrolled');
        }
    }

    _state(ev) {
        const s = ev.state;
        // a card that just (re)connected hears the last state: only a live
        // one is shown — never an old answer
        if (ev.replay && !['listening', 'thinking', 'speaking'].includes(s))
            return;
        if (s === 'listening') {
            Object.assign(this, {heard: '', answer: '', note: '', speaking: false, level: 0,
                verified: !!ev.verified});
            this.asked++;
            this._go('listening');
        } else if (s === 'thinking') {
            this.level = 0;
            this._go('thinking');
        } else if (s === 'speaking' || s === 'answer') {
            this.speaking = s === 'speaking';
            if (this.answer)
                this._go('answer');
        } else if (s === 'error') {
            this.note = ev.note || 'Something went wrong.';
            this._go('error');
        } else if (s === 'idle') {
            if (ev.dismissed) {
                this.hide_();
            } else if (ev.note) {
                Object.assign(this, {note: ev.note, noteSub: `Say “${this.phrase}” and try again.`, noteAsk: true});
                this._go('note');
            } else if (this.live) {
                this.hide_();
            }
        } else if (s === 'offline') {
            this._setOnline(false);
            if (this.live || this.view === 'answer')
                this.hide_();
        }
    }

    _enroll(ev) {
        if (ev.of)
            this.steps = ev.of;
        if (ev.status === 'listening') {
            if (ev.step !== this.step)
                this.retry = '';
            Object.assign(this, {step: ev.step, stepsDone: ev.step - 1, prompt: ev.prompt || this.prompt, level: 0});
            this._go('enroll');
        } else if (ev.status === 'ok') {
            Object.assign(this, {stepsDone: ev.step, retry: '', flash: true});
            this._later('flash', 650, () => {
                this.flash = false;
                this._render();
            });
            this._render();
        } else if (ev.status === 'retry') {
            this.retry = ev.msg || 'Once more, please.';
            this._render();
        } else if (ev.status === 'timeout') {
            this.note = ev.msg || 'Enrollment stopped.';
            this._go('enrollfail');
        }
    }

    // ── showing it ──────────────────────────────────────────────────────
    _go(view) {
        this.view = view;
        // put away, it slides into the bar as it was: anything that redraws it
        // on the way in (a late flash) draws its last face, not an empty card
        if (view !== 'hidden')
            this._face = view;
        if (view === 'hidden') {
            this._leave();
        } else {
            this._render();
            this._enter();
        }
        this._autoHide();
        if (view === 'starting')
            this._later('startWait', 30000, () => {
                if (this.view !== 'starting')
                    return;
                this.starting = false;
                this.pending = '';
                this.emit('changed');
                this.note = "Hey Guard didn't start. Is voice installed? sudo /opt/veloguard/provision/install-voice.sh";
                this._go('error');
            });
    }

    // flush under the top bar, starting under the guard's button (kept on
    // the monitor); the holder is the card plus room for its shadow
    _place() {
        const m = Main.layoutManager.primaryMonitor;
        if (!m || !this._holder)
            return;
        const [, natW] = this.get_preferred_width(-1);
        const [, natH] = this.get_preferred_height(natW);
        const [, panelY] = Main.panel.get_transformed_position();
        let x = m.x;
        if (this._anchor?.get_stage())
            x = Math.round(this._anchor.get_transformed_position()[0]);
        x = Math.max(m.x, Math.min(x, m.x + m.width - natW));
        this._holder.set_position(x - SHADOW, Math.round(panelY + Main.panel.height));
        this._holder.set_size(natW + 2 * SHADOW, natH + SHADOW);
        this.set_position(SHADOW, 0);
        // all the way in: the card and its shadow above the bar's edge
        this._tuck = natH + SHADOW;
    }

    // out of the bar, fast then settling; back in, gathering speed — solid
    // all the way, no fade either way
    _enter() {
        if (this.out && this._shown)
            return;
        this._shown = true;
        this.remove_all_transitions();
        this._place();
        if (!this.out) {
            this.translation_y = -this._tuck;
            this._holder.visible = true;
        }
        this.ease({translation_y: 0, duration: 340, mode: Clutter.AnimationMode.EASE_OUT_QUINT});
        this._bigHalo.start();
        this._smallHalo.start();
    }

    _leave() {
        this._shown = false;
        this._reading = false;
        if (!this.out)
            return;
        this.ease({
            translation_y: -this._tuck, duration: 210, mode: Clutter.AnimationMode.EASE_IN_CUBIC,
            onComplete: () => {
                if (this._shown)
                    return;
                this._holder.visible = false;
                this._bigHalo.stop();
                this._smallHalo.stop();
            },
        });
    }

    // results stay a while, then go — never while you're reading or it talks
    _autoHide() {
        this._clear('autohide');
        const v = this.view;
        if (v === 'hidden' || this.live || v === 'starting' || this._reading || this.speaking)
            return;
        const ms = v === 'answer' ? Math.max(9000, 4000 + this.answer.length * 75)
            : v === 'note' ? 4500 : v === 'enrolled' ? 9000
                : v === 'error' || v === 'enrollfail' ? 12000 : 45000;
        this._later('autohide', ms, () => this.hide_());
    }

    _render() {
        const v = this._face, hero = v !== 'answer';
        const enrolling = ['intro', 'voiceid', 'enroll', 'enrollfail', 'enrolled'].includes(v);
        this._brandId.visible = enrolling;
        this._verifiedChip.visible = this.verified && ['listening', 'thinking', 'answer'].includes(v);
        // the enrollment's progress
        this._dots.visible = v === 'enroll' || v === 'enrolled';
        if (this._dots.visible) {
            this._dots.destroy_all_children();
            for (let i = 0; i < this.steps; i++) {
                const done = i < this.stepsDone, now = v === 'enroll' && i === this.step - 1;
                this._dots.add_child(new St.Widget({style_class:
                    `vg-voice-dot${done ? ' vg-voice-dot-done' : now ? ' vg-voice-dot-now' : ''}`}));
            }
        }
        this._hero.visible = hero;
        this._answerBox.visible = !hero;
        if (hero) {
            const mode = {listening: 'listening', thinking: 'thinking', starting: 'thinking',
                enroll: this.flash ? 'flash' : 'listening', enrolled: 'done', error: 'error',
                enrollfail: 'error', note: 'dim', off: 'dim'}[v] ?? 'still';
            this._bigHalo.setMode(mode);
            const quote = v === 'thinking' && this.heard;
            this._title.text = {
                listening: 'Listening…', thinking: quote ? `“${this.heard}”` : 'Thinking…', note: this.note,
                error: 'Something went wrong', off: 'Hey Guard is off', starting: 'Starting Hey Guard…',
                intro: 'Teach VeloGuard your voice', voiceid: 'Voice ID is on', enroll: this.prompt,
                enrollfail: 'Voice ID setup stopped', enrolled: 'Voice ID is set up',
            }[v] ?? '';
            if (quote)
                this._title.add_style_class_name('vg-voice-title-quote');
            else
                this._title.remove_style_class_name('vg-voice-title-quote');
            const p = this.phrase;
            this._sub.text = {
                listening: `Try “${HINTS[this.asked % HINTS.length]}”`,
                thinking: this.heard ? `Asking ${this.brain || 'the agent'}…` : 'One moment',
                note: this.noteSub, error: this.note,
                off: `Turn it on to talk to VeloGuard. It listens on this computer only, for “${p}”.`,
                starting: 'Loading the voice engines',
                intro: `You'll say “${p}” three times, then two short questions. After that only your voice wakes VeloGuard, and your voiceprint never leaves this computer.`,
                voiceid: 'Only your voice wakes VeloGuard. If it stops recognising you (a new microphone, a cold), set it up again.',
                enroll: `Phrase ${Math.max(1, this.step)} of ${this.steps} · speak as you normally would`,
                enrollfail: this.note,
                enrolled: `Only your voice wakes VeloGuard now. Anyone else's “${p}” is ignored.`,
            }[v] ?? '';
            this._sub.visible = this._sub.text !== '';
            this._retryLabel.text = this.retry;
            this._retryLabel.visible = v === 'enroll' && this.retry !== '';
            const show = {
                askAgain: v === 'note' && this.noteAsk, close: v === 'error', tryAgain: v === 'error',
                notNow: v === 'off' || v === 'intro', turnOn: v === 'off', start: v === 'intro',
                forget: v === 'voiceid', again: v === 'voiceid', cancel: v === 'enroll',
                closeFail: v === 'enrollfail', retryEnroll: v === 'enrollfail', done: v === 'enrolled',
            };
            let any = false;
            for (const [k, b] of Object.entries(this._b)) {
                b.visible = !!show[k];
                any ||= b.visible;
            }
            this._buttons.visible = any;
        } else {
            this._smallHalo.setMode(this.speaking ? 'speaking' : 'still');
            this._heardLabel.text = this.heard ? `“${this.heard}”` : '…';
            this._answerLabel.text = this.answer;
            this._brainLabel.text = this.answerBrain || this.brain || 'VeloGuard';
        }
        if (this.out) {
            this._bigHalo.start();
            this._smallHalo.start();
        }
    }

    // ── timers ──────────────────────────────────────────────────────────
    _later(name, ms, fn) {
        this._clear(name);
        this._timers[name] = GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
            delete this._timers[name];
            fn();
            return GLib.SOURCE_REMOVE;
        });
    }

    _clear(name) {
        if (this._timers[name]) {
            GLib.source_remove(this._timers[name]);
            delete this._timers[name];
        }
    }

    destroy() {
        for (const name of Object.keys(this._timers))
            this._clear(name);
        this._cancel?.cancel();
        this._proc?.force_exit();
        this._proc = null;
        if (this._monitorsId)
            Main.layoutManager.disconnect(this._monitorsId);
        this._monitorsId = 0;
        this._anchor = null;
        Main.layoutManager.untrackChrome(this);
        const holder = this._holder;
        this._holder = null;
        Main.layoutManager.removeChrome(holder);
        super.destroy();
        holder.destroy();
    }
});

// the top bar's Hey Guard button: the card out of the bar (listening), or
// back in; right-click: Voice ID
const VoiceButton = GObject.registerClass(
class VoiceButton extends PanelMenu.Button {
    _init(popup) {
        super._init(0.0, 'Hey Guard', true);
        this._popup = popup;
        this.add_child(new St.Icon({icon_name: 'audio-input-microphone-symbolic', style_class: 'system-status-icon'}));
    }

    vfunc_event(event) {
        const t = event.type();
        if (t !== Clutter.EventType.BUTTON_RELEASE && t !== Clutter.EventType.TOUCH_END)
            return Clutter.EVENT_PROPAGATE;
        if (t === Clutter.EventType.BUTTON_RELEASE && event.get_button() === Clutter.BUTTON_SECONDARY)
            this._popup.setup();
        else
            this._popup.toggle();
        return Clutter.EVENT_STOP;
    }
});

// quick settings: Hey Guard on/off; its menu asks now or sets up Voice ID
const VoiceToggle = GObject.registerClass(
class VoiceToggle extends QuickMenuToggle {
    _init(popup) {
        super._init({title: 'Hey Guard', iconName: 'audio-input-microphone-symbolic', toggleMode: false});
        this._popup = popup;
        this.menu.setHeader('audio-input-microphone-symbolic', 'Hey Guard', 'VeloGuard, by voice — on this computer only');
        this.menu.addAction('Ask now', () => popup.ask());
        this._voiceIdItem = this.menu.addAction('Voice ID…', () => popup.setup());
        this.connect('clicked', () => (popup.online ? popup.turnOff() : popup.turnOn()));
        this._sig = popup.connect('changed', () => this._sync());
        this._sync();
    }

    _sync() {
        const p = this._popup;
        this.checked = p.online || p.starting;
        this.subtitle = p.starting && !p.online ? 'Starting…' : p.online ? (p.voiceid ? 'Voice ID on' : 'Any voice') : null;
        this._voiceIdItem.label.text = p.voiceid ? 'Voice ID…' : 'Set up Voice ID…';
    }

    destroy() {
        if (this._sig)
            this._popup.disconnect(this._sig);
        this._sig = 0;
        super.destroy();
    }
});

// ── "Update VeloGuardOS on restart" in the restart dialog ────────────────
// Wrapped so a GNOME change can never block a restart: worst case the
// checkbox just doesn't appear.
function pendingVersion() {
    try {
        const [ok, bytes] = GLib.file_get_contents(PENDING);
        if (!ok)
            return null;
        return JSON.parse(new TextDecoder().decode(bytes)).version || 'pending';
    } catch (_e) {
        return null;
    }
}

let _origOpen = null, _origConfirm = null;

function ensureCheckbox(dlg) {
    const v = pendingVersion();
    const showable = dlg._type === 1 || dlg._type === 2;   // shutdown / restart
    if (!dlg._veloCheck) {
        if (!v || !showable)
            return;
        dlg._veloCheck = new CheckBox('Update VeloGuardOS on restart');
        const box = dlg._messageDialogContent ?? dlg.contentLayout ?? null;
        if (box && box.add_child)
            box.add_child(dlg._veloCheck);
    }
    if (dlg._veloCheck) {
        dlg._veloCheck.visible = !!v && showable;
        const label = dlg._veloCheck.getLabelActor && dlg._veloCheck.getLabelActor();
        if (v && label)
            label.text = `Update VeloGuardOS (kernel ${v}) on restart`;
    }
}

function patchEndSession() {
    const proto = EndSessionDialog.EndSessionDialog?.prototype;
    if (!proto)
        return;
    _origOpen = proto.open;
    proto.open = function (...args) {
        try {
            ensureCheckbox(this);
        } catch (e) {
            logError(e, 'veloguard');
        }
        return _origOpen.apply(this, args);
    };
    if (typeof proto._confirm === 'function') {
        _origConfirm = proto._confirm;
        proto._confirm = function (signal) {
            try {
                if (this._veloCheck?.visible && this._veloCheck.checked)
                    GLib.spawn_sync(null, ARM, null, GLib.SpawnFlags.SEARCH_PATH, null);
            } catch (e) {
                logError(e, 'veloguard');
            }
            return _origConfirm.call(this, signal);
        };
    }
}

function unpatchEndSession() {
    const proto = EndSessionDialog.EndSessionDialog?.prototype;
    if (!proto)
        return;
    if (_origOpen)
        proto.open = _origOpen;
    if (_origConfirm)
        proto._confirm = _origConfirm;
    _origOpen = _origConfirm = null;
}

// ── where the sound plays ───────────────────────────────────────────────────
// `veloguard-sound watch` gives the sound to the device connected last and
// writes what happened into its state file. The volume has GNOME's own pop-up.
const SOUND_ICONS = {       // (the computer's own speakers: the computer)
    laptop: 'computer', computer: 'computer', speakers: 'audio-speakers', bluetooth: 'audio-speakers',
    headphones: 'audio-headphones', buds: 'audio-headphones', headset: 'audio-headset', tv: 'video-display',
};

// Its buttons are the changer: out from the start, not only under the pointer.
const OpenPolicy = GObject.registerClass(
class OpenPolicy extends MessageTray.NotificationGenericPolicy {
    get forceExpanded() {
        return true;
    }
});

class SoundNote {
    constructor() {
        this._file = Gio.File.new_for_path(`${GLib.get_user_runtime_dir()}/veloguard/sound.json`);
        this._at = this._read()?.at;
        this._monitor = this._file.monitor_file(Gio.FileMonitorFlags.WATCH_MOVES, null);
        this._monitor.connect('changed', () => this._look());
    }

    destroy() {
        this._monitor.cancel();
        this._close();
    }

    _close() {
        if (this._timer)
            GLib.source_remove(this._timer);
        this._timer = 0;
        this._source?.destroy();
    }

    _read() {
        try {
            return JSON.parse(new TextDecoder().decode(this._file.load_contents(null)[1]));
        } catch (_e) {
            return null;            // not there yet
        }
    }

    _look() {
        const sound = this._read();
        if (!sound || sound.at === this._at)
            return;
        this._at = sound.at;
        const playing = sound.outputs?.find(o => o.active);
        // picked in the quick settings: they show it already
        if (sound.why && playing && !Main.panel.statusArea.quickSettings.menu.isOpen)
            this._show(playing, sound);
    }

    _show(playing, {why, what, outputs}) {
        this._close();
        const source = this._source = new MessageTray.Source({
            title: 'Sound', iconName: 'audio-speakers-symbolic', policy: new OpenPolicy(),
        });
        source.connect('destroy', () => {
            if (this._source === source)
                this._source = null;
        });
        Main.messageTray.add(source);
        const news = {connected: 'Connected. ', gone: `${what} disconnected. `}[why] ?? '';
        const note = new MessageTray.Notification({
            source, title: playing.name, body: `${news}The sound plays here now.`,
            iconName: `${SOUND_ICONS[playing.kind] ?? 'audio-card'}-symbolic`,
            isTransient: true, forFeedback: true,       // over a full-screen film too
        });
        for (const {id, name} of outputs.filter(o => !o.active).slice(0, 3))
            note.addAction(name, () => Gio.Subprocess.new(['veloguard-sound', 'use', id], Gio.SubprocessFlags.NONE));
        source.addNotification(note);
        // GNOME keeps a banner until someone touches the mouse: not this one, over a film
        this._timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 7, () => {
            if (Main.messageTray._pointerInNotification)
                return GLib.SOURCE_CONTINUE;
            this._timer = 0;
            this._close();
            return GLib.SOURCE_REMOVE;
        });
    }
}

export default class VeloGuardExtension extends Extension {
    enable() {
        this._state = new State();
        this._guard = new GuardButton(this._state);
        this._usage = new UsageButton(this._state);
        // left of the clock: the guard right after Activities, AI usage at the
        // start of the status area (like the bar on the other desktops)
        Main.panel.addToStatusArea('veloguard-guard', this._guard, 1, 'left');
        Main.panel.addToStatusArea('veloguard-usage', this._usage, 0, 'right');
        this._voice = new VoicePopup();
        // Hey Guard right after the guard; the card hangs under the two
        this._voiceButton = new VoiceButton(this._voice);
        Main.panel.addToStatusArea('veloguard-voice', this._voiceButton, 2, 'left');
        this._voice.anchorTo(this._guard);
        this._indicator = new Indicator(this._state, this._voice);
        Main.panel.statusArea.quickSettings.addExternalIndicator(this._indicator);
        this._sound = new SoundNote();
        try {
            patchEndSession();
        } catch (e) {
            logError(e, 'veloguard endSession');
        }
        this._dbus = Gio.DBusExportedObject.wrapJSObject(DBUS_IFACE, this);
        this._dbus.export(Gio.DBus.session, '/io/veloguard/Shell');
    }

    disable() {
        this._dbus?.unexport();
        this._dbus = null;
        try {
            unpatchEndSession();
        } catch (e) {
            logError(e, 'veloguard');
        }
        this._sound?.destroy();
        this._sound = null;
        this._indicator?.destroy();
        this._indicator = null;
        this._voiceButton?.destroy();
        this._voiceButton = null;
        this._voice?.destroy();
        this._voice = null;
        this._guard?.destroy();
        this._guard = null;
        this._usage?.destroy();
        this._usage = null;
        this._state?.destroy();
        this._state = null;
    }

    // D-Bus methods (VeloGuard's keys on GNOME call these)
    ShowGuardMenu() {
        this._guard?.menu.toggle();
    }

    ShowVpnMenu() {
        this._guard?.openVpn();
    }

    ShowQuickSettings() {
        Main.panel.statusArea.quickSettings.menu.toggle();
    }

    ShowUsage() {
        this._usage?.menu.toggle();
    }

    ShowNotifications() {
        Main.panel.statusArea.dateMenu.menu.toggle();
    }

    Screenshot() {
        Main.screenshotUI?.open();
    }

    VoiceAsk() {
        this._voice?.ask();
    }

    VoiceToggle() {
        this._voice?.toggle();
    }

    ShowVoiceSetup() {
        this._voice?.setup();
    }
}
