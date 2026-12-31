// The gate itself: on the main monitor two clipped leaves of one scene, the
// shield on the seam between them as their lock; on the others the picture and
// the clock. The numbers are those of the SDDM theme (../../sddm/veloguard).
import Cairo from 'cairo';
import Clutter from 'gi://Clutter';
import GdkPixbuf from 'gi://GdkPixbuf';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Pango from 'gi://Pango';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const PICTURE = '/usr/share/veloguard/themes/aurora/background.jpg';
const NIGHT = [7, 10, 22], DEEP = [11, 16, 48], ICE = [227, 233, 255];
const ELECTRIC = [79, 124, 255], CYAN = [58, 215, 255], EMBER = [255, 138, 61];
const WHITE = [255, 255, 255], HEART = [11, 23, 40];
// the six ring nodes, clockwise from the top, in the logo's coordinates
const NODES = [[0, -64], [39.84, -41], [39.84, 5], [0, 28], [-39.84, 5], [-39.84, -41]];

const rgba = (c, a = 1) => `rgba(${c[0]},${c[1]},${c[2]},${a})`;
const mix = (a, b, t) => a.map((v, i) => v + (b[i] - v) * t);
const unit = t => Math.max(0, Math.min(1, t));
const out = t => 1 - (1 - t) ** 3;
const tint = i => i % 3 === 0 ? ELECTRIC : i < 3 ? EMBER : CYAN;

export function measure(monitor) {
    const {width, height} = monitor;
    const u = Math.min(height / 1080, width / 1600);
    const shieldY = height * .37;
    const tip = shieldY + 165 * u;
    // .73em is the height of JetBrains Mono's capitals
    const nameBaseline = tip + (46 + 40 * .73) * u;
    const fieldTop = nameBaseline + 26 * u;
    return {
        width, height, u, shieldY, tip, nameBaseline, fieldTop,
        half: Math.round(width / 2),
        messageTop: fieldTop + 66 * u,
        narrow: width < 1250 * height / 1080,
    };
}

function box(parent, x, y, width, height, style = null, params = {}) {
    const actor = new St.Widget({x, y, width, height, style, ...params});
    parent.add_child(actor);
    return actor;
}

const gradient = (from, to, direction) =>
    `background-gradient-direction: ${direction}; background-gradient-start: ${from}; background-gradient-end: ${to};`;

// a drawing area that `paint` draws
function canvas(parent, x, y, width, height, paint) {
    const area = new St.DrawingArea({x, y, width, height});
    area.connect('repaint', () => {
        const cr = area.get_context();
        try {
            paint(cr);
        } catch (e) {
            console.error(`veloguard-login: drawing: ${e}\n${e.stack}`);
        }
        cr.$dispose();
    });
    parent.add_child(area);
    return area;
}

function fill(cr, pattern, stops, color) {
    for (const [at, alpha] of stops)
        pattern.addColorStopRGBA(at, color[0] / 255, color[1] / 255, color[2] / 255, alpha);
    cr.setSource(pattern);
}

export class Gate {
    constructor(group, dialog, path) {
        this._group = group;
        this._dialog = dialog;
        this._path = path;
        this._interface = new Gio.Settings({schema_id: 'org.gnome.desktop.interface'});
        this._state = {typed: 0, checking: false, idle: false, list: false};
        // when each movement began, in µs; 0: not yet
        this._since = {arrive: 0, wrong: 0, open: 0, check: 0};
        this._strikes = [0, 0, 0, 0, 0, 0];
        this._last = -1;
        this._actors = [];
        this._timeline = new Clutter.Timeline({actor: group, duration: 1000, repeat_count: -1});
        this._timeline.connect('new-frame', () => this._frame());
        // when the greeter shuts down its actors go first: stop before the
        // clock writes into what is gone
        this._gone = group.connect('destroy', () => {
            this._gone = 0;
            this._actors = [];
            this._views = [];
            this._clocks = [];
            this._pictures = [];
            this.destroy();
        });
        this.build();
        this._tick = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 1, () => {
            this._clock();
            return GLib.SOURCE_CONTINUE;
        });
    }

    destroy() {
        this._timeline.stop();
        if (this._tick)
            GLib.source_remove(this._tick);
        this._tick = 0;
        if (this._gone)
            this._group.disconnect(this._gone);
        this._gone = 0;
        this._clear();
    }

    _clear() {
        for (const actor of this._actors.splice(0))
            actor.destroy();
        this._views = [];
        this._clocks = [];
        this._pictures = [];
    }

    // GNOME turns animations off where drawing is slow (no 3D in the machine),
    // and for those who ask: then nothing moves here either
    get _motion() {
        return St.Settings.get().enable_animations;
    }

    build() {
        this._clear();
        const monitors = Main.layoutManager.monitors;
        monitors.forEach((monitor, index) => {
            const primary = index === Main.layoutManager.primaryIndex;
            const m = measure(monitor);
            const scene = box(this._group, monitor.x, monitor.y, m.width, m.height,
                `background-color: ${rgba(NIGHT)};`, {clip_to_allocation: true});
            this._group.set_child_below_sibling(scene, null);
            this._actors.push(scene);
            if (primary)
                this._gate(scene, m);
            else
                this._backdrop(this._leaf(scene, m, 0, m.width), m, false);
        });
        this._clock();
        this._frame();
    }

    _leaf(scene, m, x, width) {
        const leaf = box(scene, x, 0, width, m.height, null, {clip_to_allocation: true});
        // the whole scene, of which this leaf shows its part
        return box(leaf, -x, 0, m.width, m.height);
    }

    _gate(scene, m) {
        const {u, half, width, height} = m;
        const behind = box(scene, 0, 0, width, height);
        const deep = box(behind, 0, 0, width, height, `background-color: ${rgba(DEEP)};`, {opacity: 0});
        const wide = width * .4;
        const light = box(behind, half - wide, 0, wide * 2, height, null, {opacity: 0});
        box(light, 0, 0, wide, height, gradient(rgba(ELECTRIC, 0), rgba(ELECTRIC, .5), 'horizontal'));
        box(light, wide, 0, wide, height, gradient(rgba(ELECTRIC, .5), rgba(ELECTRIC, 0), 'horizontal'));
        const ember = box(behind, 0, 0, width, height, `background-color: ${rgba(EMBER)};`, {opacity: 0});

        const view = {m, deep, light, ember, leaves: [], edges: [], locks: [], seams: [], lights: []};
        const edge = Math.max(2, Math.round(2 * u));
        for (const side of [0, 1]) {
            const x = side ? half : 0, w = side ? width - half : half;
            const whole = this._leaf(scene, m, x, w);
            const leaf = whole.get_parent();
            view.leaves.push(leaf);
            this._backdrop(whole, m, true, view);
            // the seam's edge, once it turns bright
            const bright = box(leaf, side ? 0 : w - edge * 2, 0, edge * 2, height, null, {opacity: 0});
            box(bright, side ? 0 : edge, 0, edge, height, `background-color: ${rgba(ICE)};`);
            box(bright, side ? edge : 0, 0, edge, height, `background-color: ${rgba(side ? EMBER : CYAN)};`);
            view.edges.push(bright);
        }
        // ember spilling over the edges while the gate is jolted
        const spill = box(scene, half - 90 * u, 0, 180 * u, height, null, {opacity: 0});
        box(spill, 0, 0, 90 * u, height, gradient(rgba(EMBER, 0), rgba(EMBER, .55), 'horizontal'));
        box(spill, 90 * u, 0, 90 * u, height, gradient(rgba(EMBER, .55), rgba(EMBER, 0), 'horizontal'));
        view.spill = spill;
        this._views.push(view);
    }

    // picture, veils and clock; with the gate: glow, seam and lock too
    _backdrop(parent, m, primary, view = null) {
        const {u, width, height} = m;
        const picture = box(parent, 0, 0, width, height,
            gradient(rgba(NIGHT), rgba(DEEP), 'vertical'), {clip_to_allocation: true});
        const [format, w, h] = GdkPixbuf.Pixbuf.get_file_info(PICTURE);
        if (format) {
            // larger than the screen and held at its top, so that the aurora's
            // ember ribbon passes below the field and its message
            const wide = Math.max(width * 1.15, height * 1.15 * w / h);
            const image = box(picture, (width - wide) / 2, 0, wide, wide * h / w,
                `background-image: url("file://${PICTURE}"); background-size: cover;`);
            this._pictures.push(image);
            this._drift(image, width * .02, 1, 22500);
        }
        const art = canvas(parent, 0, 0, width, height, cr => this._paint(cr, m, primary));
        if (view)
            view.seams.push(art);
        if (primary)
            this._lights(parent, m, view);
        if (primary) {
            const k = 330 * u / 212;
            const x = width / 2 - 106 * k, y = m.shieldY - 165 * u;
            for (const [side, at] of [['left', 0], ['right', 106 * k]]) {
                box(parent, x + at, y, 106 * k, 212 * k,
                    `background-image: url("file://${this._path}/shield-${side}.png"); background-size: contain;`);
            }
            view.locks.push(canvas(parent, x, y, 212 * k, 212 * k, cr => this._lock(cr, k)));
        }
        this._face(parent, m, primary);
    }

    _drift(image, by, way, duration) {
        if (!this._motion || !image.mapped)
            return;
        image.ease({
            translation_x: by * way, duration,
            mode: Clutter.AnimationMode.EASE_IN_OUT_SINE,
            onComplete: () => this._drift(image, by, -way, 45000),
        });
    }

    _paint(cr, m, primary) {
        const {u, width, height} = m;
        const band = (y, h, from, to) => {
            fill(cr, new Cairo.LinearGradient(0, y, 0, y + h), [[0, from], [1, to]], NIGHT);
            cr.rectangle(0, y, width, h);
            cr.fill();
        };
        band(0, height, .3, .3);
        band(0, height * .25, .45, 0);
        band(height * .65, height * .35, 0, .6);
        if (!primary)
            return;

        const radial = (x, y, rx, ry, stops, color) => {
            cr.save();
            cr.translate(x, y);
            cr.scale(1, ry / rx);
            fill(cr, new Cairo.RadialGradient(0, 0, 0, 0, 0, rx), stops, color);
            cr.arc(0, 0, rx, 0, 2 * Math.PI);
            cr.fill();
            cr.restore();
        };
        // a soft shade behind name, field and message, for their contrast
        radial(width / 2, m.fieldTop, 600 * u, 252 * u, [[0, .6], [.35, .5], [.7, .2], [1, 0]], NIGHT);
        radial(width / 2, m.shieldY, 310 * u, 310 * u, [[0, .22], [1, 0]], ELECTRIC);

        cr.setSourceRGBA(ICE[0] / 255, ICE[1] / 255, ICE[2] / 255, .14);
        const w = Math.max(1, Math.round(u));
        for (const [from, to] of this._segments(m)) {
            cr.rectangle(Math.floor(width / 2 - w / 2), from, w, to - from);
            cr.fill();
        }
    }

    // where the seam shows: not through the clock, the name, the field or a list
    _segments(m, list = this._state.list) {
        const above = [m.narrow ? m.shieldY - 189 * m.u : 0, m.shieldY];
        if (list)
            return [above];
        return [above, [m.tip, m.nameBaseline - 46 * m.u], [m.messageTop + 40 * m.u, m.height]];
    }

    // the lights that run along the seam into the shield while PAM checks
    _lights(parent, m, view) {
        const {u, width, height} = m;
        const w = Math.max(3, Math.round(3 * u)), long = 160 * u;
        const segments = this._segments(m, false);
        const above = segments[0];
        for (const [from, to] of segments) {
            const upwards = from !== above[0];
            const runway = box(parent, Math.floor(width / 2 - w / 2), from, w, to - from, null,
                {clip_to_allocation: true, visible: false});
            const light = box(runway, 0, 0, w, long,
                gradient(rgba(CYAN, upwards ? 1 : 0), rgba(CYAN, upwards ? 0 : 1), 'vertical'));
            const start = upwards ? height : from - long;
            const end = upwards ? m.shieldY : above[1];
            view.lights.push({runway, light, from, start, end});
        }
    }

    _lock(cr, k) {
        const t = GLib.get_monotonic_time();
        const px = x => (x + 106) * k, py = y => (y + 104) * k;
        const source = c => cr.setSourceRGB(c[0] / 255, c[1] / 255, c[2] / 255);
        const dot = (x, y, r, color) => {
            source(color);
            cr.arc(px(x), py(y), r * k, 0, 2 * Math.PI);
            cr.fill();
        };
        const wire = mix(WHITE, EMBER, this._flash(t));
        const drawn = this._ringDraw(t);
        cr.setLineWidth(4.6 * k);
        cr.setLineCap(Cairo.LineCap.ROUND);
        source(wire);
        NODES.forEach(([x, y], i) => {
            const [nx, ny] = NODES[(i + 1) % 6];
            const part = unit(drawn * 6 - i);
            if (part > 0) {
                cr.moveTo(px(x), py(y));
                cr.lineTo(px(x + (nx - x) * part), py(y + (ny - y) * part));
                cr.stroke();
            }
            cr.moveTo(px(x * .74), py(-18 + (y + 18) * .74));
            cr.lineTo(px(x * .36), py(-18 + (y + 18) * .36));
            cr.stroke();
        });

        NODES.forEach(([x, y], i) => {
            const lit = this._state.typed > i;
            const age = this._strikes[i] ? (t - this._strikes[i]) / 1000 : Infinity;
            // 1 → 1.45× in 80 ms, settling at 1.15× by 220 ms
            const size = !lit ? 1 : age < 80 ? 1 + .45 * out(age / 80)
                : age < 220 ? 1.45 - .3 * out((age - 80) / 140) : 1.15;
            const level = .4 + .6 * (1 - unit(age / 900) ** 2);
            dot(x, y, 9.5 * size, WHITE);
            dot(x, y, 4.9 * size, lit ? mix(HEART, tint(i), level) : HEART);
            if (lit && age < 170)   // the small light, down its spoke
                dot(x * (1 - age / 170), -18 + (y + 18) * (1 - age / 170), 4, mix(tint(i), WHITE, .35));
        });

        // the core blinks as the light arrives
        let blink = 0, color = WHITE;
        if (this._last >= 0) {
            const age = (t - this._strikes[this._last]) / 1000 - 170;
            blink = age < 0 ? 0 : age < 60 ? age / 60 : 1 - unit((age - 60) / 220);
            color = tint(this._last);
        }
        dot(0, -18, 9.5 * (1 + .35 * blink), mix(WHITE, color, blink));
    }

    // --- the clock -----------------------------------------------------------
    _face(parent, m, primary) {
        const {u, width} = m;
        const scale = St.ThemeContext.get_for_stage(global.stage).scale_factor;
        const ink = (size, weight, alpha) => {
            const label = new St.Label({
                style: `font-family: "JetBrainsMono Nerd Font", monospace; font-size: ${size * u / scale}px;` +
                    `font-weight: ${weight}; color: ${rgba(ICE, alpha)};` +
                    `text-shadow: 0 ${2 / scale}px ${Math.min(size / 8, 8) * u / scale}px ${rgba(NIGHT, .7)};`,
            });
            label.clutter_text.ellipsize = Pango.EllipsizeMode.NONE;
            parent.add_child(label);
            return label;
        };
        const clock = {m, primary};
        if (primary && !m.narrow) {
            clock.hours = ink(230, 800, .92);
            clock.minutes = ink(230, 800, .92);
            clock.ampm = ink(40, 400, .7);
            clock.weekday = ink(26, 400, .7);
            clock.day = ink(26, 400, .7);
        } else {
            const size = primary ? 120 : 230;
            clock.time = ink(size, 800, .92);
            clock.ampm = ink(32, 400, .7);
            clock.date = ink(26, 400, .7);
            clock.dateLine = primary ? m.shieldY - 205 * u : m.shieldY + 100 * u;
        }
        clock.width = width;
        this._clocks.push(clock);
    }

    _clock() {
        const now = GLib.DateTime.new_now_local();
        const twelve = this._interface.get_string('clock-format') === '12h';
        const hours = twelve ? String(now.get_hour() % 12 || 12) : now.format('%H');
        const minutes = now.format('%M');
        const ampm = twelve ? now.format('%p') : '';
        const capital = s => s.charAt(0).toUpperCase() + s.slice(1);
        const weekday = capital(now.format('%A'));
        let day;
        try {
            const locale = (GLib.getenv('LC_TIME') || GLib.getenv('LANG') || 'en').split(/[.@]/)[0].replace('_', '-');
            day = new Intl.DateTimeFormat(locale, {day: 'numeric', month: 'long'}).format(new Date());
        } catch {
            day = now.format('%e %B').trim();
        }

        // a label that shrinks or moves can leave its shadow's edge behind
        const shown = `${hours}:${minutes}`;
        if (shown !== this._shown)
            this._group.queue_redraw();
        this._shown = shown;

        for (const c of this._clocks) {
            const {u, width, shieldY} = c.m;
            // by the ink, not the text's box; returns where the ink ends
            const put = (label, text, baseline, {left, right, centre}) => {
                label.text = text;
                label.ensure_style();
                const layout = label.clutter_text.get_layout();
                const [extents] = layout.get_pixel_extents();
                const x = left ?? (right !== undefined ? right - extents.width : centre - extents.width / 2);
                label.set_position(Math.round(x - extents.x), Math.round(baseline - layout.get_baseline() / Pango.SCALE));
                return x + extents.width;
            };
            if (c.hours) {
                const edge = 330 * u * 94 / 212 + 120 * u;
                // JetBrains Mono's digits are .73em high
                const baseline = shieldY + 230 * u * .73 / 2;
                const left = width / 2 + edge, right = width / 2 - edge;
                put(c.hours, hours, baseline, {right});
                const end = put(c.minutes, minutes, baseline, {left});
                put(c.ampm, ampm, baseline, {left: end + 16 * u});
                put(c.weekday, weekday, baseline + 54 * u, {right});
                put(c.day, day, baseline + 54 * u, {left});
            } else {
                const end = put(c.time, `${hours}:${minutes}`, c.dateLine - 54 * u, {centre: width / 2});
                put(c.ampm, ampm, c.dateLine - 54 * u, {left: end + 12 * u});
                put(c.date, `${weekday}, ${day}`, c.dateLine, {centre: width / 2});
            }
        }
    }

    // --- what happens -----------------------------------------------------------
    appear() {
        this._since.arrive = GLib.get_monotonic_time();
        this._move();
    }

    typed(length) {
        if (length > this._state.typed) {
            this._last = (length - 1) % 6;
            this._strikes[this._last] = this._motion ? GLib.get_monotonic_time() : 1;
        }
        if (length === 0)
            this._last = -1;
        this._state.typed = length;
        this._move();
    }

    checking(on) {
        if (on === this._state.checking)
            return;
        this._state.checking = on;
        this._since.check = GLib.get_monotonic_time();
        this._move();
    }

    wrong() {
        this._since.wrong = GLib.get_monotonic_time();
        this._move();
    }

    open() {
        this._since.open = GLib.get_monotonic_time();
        this._move();
    }

    rest(idle) {
        this._state.idle = idle;
        for (const image of this._pictures) {
            if (idle) {
                image.remove_all_transitions();
            } else {
                this._drift(image, image.get_parent().width * .02, 1, 22500);
            }
        }
    }

    listShown(shown) {
        this._state.list = shown;
        for (const view of this._views) {
            view.seams.forEach(area => area.queue_repaint());
            view.lights.slice(1).forEach(l => (l.runway.opacity = shown ? 0 : 255));
        }
    }

    _move() {
        if (!this._timeline.is_playing())
            this._timeline.start();
        this._frame();
    }

    _ms(since, t) {
        return since ? (t - since) / 1000 : Infinity;
    }

    _ringDraw(t) {
        return this._motion ? unit((this._ms(this._since.arrive, t) - 430) / 270) : 1;
    }

    _flash(t) {
        return 1 - unit(this._ms(this._since.wrong, t) / 700) ** 2;
    }

    // how far the leaves are apart after a wrong password, in u
    _jolt(t) {
        const ms = this._ms(this._since.wrong, t);
        if (!this._motion || ms >= 310)
            return 0;
        if (ms < 70)
            return 12 * out(ms / 70);
        if (ms < 180)
            return 12 * (1 - ((ms - 70) / 110) ** 2);
        if (ms < 240)
            return 4 * out((ms - 180) / 60);
        return 4 * (1 - ((ms - 240) / 70) ** 2);
    }

    _frame() {
        const t = GLib.get_monotonic_time();
        const motion = this._motion;
        const arrive = !this._since.arrive ? 0 : motion ? out(unit(this._ms(this._since.arrive, t) / 520)) : 1;
        const opening = this._since.open ? this._ms(this._since.open, t) : -1;
        const bright = unit(opening / 120);
        // fast at first: the session may cut it off
        const p = unit((opening - 120) / 520);
        const opened = p < .5 ? 4 * p ** 3 * .9 + p * .1 : 1 - (2 - 2 * p) ** 4 / 2;
        const jolt = this._jolt(t);

        for (const view of this._views) {
            const {u, half, width} = view.m;
            const apart = ((1 - arrive) * 40 + jolt) * u / 2;
            view.leaves.forEach((leaf, side) => {
                const way = side ? 1 : -1;
                leaf.translation_x = motion ? way * (apart + opened * (side ? width - half : half)) : 0;
                leaf.opacity = 255 * arrive * (motion ? 1 : 1 - opened);
            });
            view.edges.forEach(e => (e.opacity = 255 * bright));
            view.deep.opacity = bright ? 255 : 0;
            view.light.opacity = bright ? 255 * (1 - opened) : 0;
            view.ember.opacity = 255 * unit(jolt / 4);
            view.spill.opacity = 255 * unit(jolt / 12);
            const run = (this._ms(this._since.check, t) % 900) / 900;
            view.lights.forEach(({runway, light, from, start, end}) => {
                runway.visible = this._state.checking && motion && !this._state.idle;
                light.y = start + run * (end - start) - from;
            });
            view.locks.forEach(area => area.queue_repaint());
        }

        const busy = (this._state.checking && motion) || this._ms(this._since.arrive, t) < 720 ||
            this._ms(this._since.wrong, t) < 720 || (opening >= 0 && opening < 660) ||
            (motion && this._strikes.some(at => this._ms(at, t) < 920));
        if (!busy)
            this._timeline.stop();
    }
}
