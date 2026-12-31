// VeloGuardOS's login screen on GDM: the gate (scene.js) behind GDM's own login
// dialog, and that dialog's pieces put and styled to fit it. GDM keeps doing the
// logging in. Nobody may be locked out by this: every change records how to take
// it back, and if anything is missing they are all taken back and the stock
// greeter stays.
import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import St from 'gi://St';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {AuthPromptStatus} from 'resource:///org/gnome/shell/gdm/authPrompt.js';

import {Gate, measure} from './scene.js';

const IDLE_MS = 60000;

// puts an actor where `place` says, after its parent has allocated it
const Place = GObject.registerClass(
class VeloGuardPlace extends Clutter.Constraint {
    _init(place) {
        super._init();
        this._place = place;
    }

    vfunc_update_allocation(actor, box) {
        try {
            this._place(actor, box);
        } catch (e) {
            console.error(`veloguard-login: ${e}\n${e.stack}`);
        }
    }
});

export default class VeloGuardLogin extends Extension {
    enable() {
        this._undo = [];
        this._guard(() => this._awaitDialog());
    }

    disable() {
        for (const undo of this._undo.splice(0).reverse()) {
            try {
                undo();
            } catch (e) {
                console.error(`veloguard-login: undoing: ${e}`);
            }
        }
    }

    _guard(step) {
        try {
            step();
        } catch (e) {
            console.error(`veloguard-login: the stock login screen stays: ${e}\n${e.stack}`);
            this.disable();
        }
    }

    _connect(object, signal, handler) {
        const id = object.connect(signal, (...args) => {
            try {
                handler(...args);
            } catch (e) {
                console.error(`veloguard-login: ${signal}: ${e}\n${e.stack}`);
            }
        });
        this._undo.push(() => object.disconnect(id));
    }

    _later(ms, step) {
        let id = GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
            id = 0;
            this._guard(step);
            return GLib.SOURCE_REMOVE;
        });
        this._undo.push(() => id && GLib.source_remove(id));
    }

    // sets a property and remembers what it was
    _set(object, name, value) {
        const was = object[name];
        object[name] = value;
        this._undo.push(() => (object[name] = was));
    }

    _style(actor, style) {
        const was = actor.get_style();
        actor.set_style(style);
        this._undo.push(() => actor.set_style(was));
    }

    _class(actor, name) {
        actor.add_style_class_name(name);
        this._undo.push(() => actor.remove_style_class_name(name));
    }

    // extensions may be loaded before the dialog is made
    _awaitDialog() {
        const shield = Main.screenShield;
        if (!shield?._lockDialogGroup)
            throw new Error('no screen shield');
        if (shield._dialog) {
            this._attach(shield);
            return;
        }
        const group = shield._lockDialogGroup;
        let waiting = true;
        this._connect(group, 'child-added', () => {
            if (!waiting)
                return;
            waiting = false;
            // the dialog adds itself before it has built what's in it
            this._later(0, () => this._attach(shield));
        });
    }

    _attach(shield) {
        const group = shield._lockDialogGroup;
        const dialog = shield._dialog;
        const prompt = dialog?._authPrompt;
        const need = {
            dialog, prompt,
            users: dialog?._userList, userBox: dialog?._userSelectionBox,
            notListed: dialog?._notListedButton,
            logo: dialog?._logoBin, userWell: prompt?._userWell,
            inputWell: prompt?._inputWell, message: prompt?._message,
            password: prompt?._passwordEntry, text: prompt?._textEntry,
            entryArea: prompt?._entryArea, buttonWell: prompt?._defaultButtonWell,
            next: prompt?._nextButton, caps: prompt?._capsLockWarningLabel,
            verifier: prompt?._userVerifier,
            left: Main.panel?._leftBox, center: Main.panel?._centerBox,
        };
        const missing = Object.keys(need).filter(name => !need[name]);
        if (missing.length)
            throw new Error(`GNOME Shell has no ${missing.join(', ')}`);

        const gate = new Gate(group, dialog, this.path);
        this._undo.push(() => gate.destroy());
        this._connect(Main.layoutManager, 'monitors-changed', () => {
            gate.build();
            dialog.queue_relayout();
        });

        // the top bar keeps its right side, and no background
        this._set(need.left, 'visible', false);
        this._set(need.center, 'visible', false);
        this._style(Main.panel, 'background-color: transparent;');
        this._set(need.logo, 'visible', false);
        this._class(dialog, 'veloguard-login');

        this._dress(gate, need);
        this._follow(gate, need);
        this._people(need);
        this._watchIdle(group, gate);
        this._capitalLayout(Main.panel.statusArea?.keyboard?._container);
        this._singleUser(dialog);
        gate.appear();
    }

    // --- GDM's pieces, put where the design has them -------------------------
    _dress(gate, {dialog, prompt, userBox, userWell, inputWell, message, password, text, entryArea, buttonWell, next, caps}) {
        const size = () => measure(Main.layoutManager.primaryMonitor);
        const px = v => `${v * size().u / St.ThemeContext.get_for_stage(global.stage).scale_factor}px`;

        const restyle = () => {
            dialog.set_style(`font-size: ${px(20)};`);
            for (const entry of [password, text]) {
                entry.set_style(`height: ${px(52)}; padding: 0 0 0 ${entry === password ? '32px' : '0'};` +
                    `font-size: ${px(entry === password ? 30 : 22)};`);
            }
            prompt._mainBox?.set_style(`height: ${px(52)};`);
            entryArea.set_style(`width: ${px(400)};`);
            message.set_style(`font-size: ${px(18)}; margin-top: ${px(14)};`);
            caps.set_style(`font-size: ${px(18)}; padding: ${px(14)} 0 0 0;`);
        };
        this._set(entryArea, 'x_align', Clutter.ActorAlign.CENTER);
        restyle();
        this._undo.push(() => {
            for (const actor of [dialog, password, text, prompt._mainBox, entryArea, message, caps])
                actor?.set_style(null);
        });
        this._connect(Main.layoutManager, 'monitors-changed', restyle);

        // the name, without the picture; GDM makes a new one for every person
        const hideAgain = avatar => avatar.visible && avatar.hide();
        const name = widget => {
            if (!widget)
                return;
            // GDM shows it again each time it clears the prompt
            const avatar = widget._avatar;
            avatar?.hide();
            avatar?.connect('notify::visible', hideAgain);
            widget._label?.set_style(`margin: 0 0 ${px(12)} 0;`);
        };
        name(userWell.get_child());
        // (get_child() doesn't know the new one yet while this is emitted)
        this._connect(userWell, 'child-added', (_, widget) => name(widget));
        this._undo.push(() => {
            const avatar = userWell.get_child()?._avatar;
            if (avatar) {
                GObject.signal_handlers_disconnect_by_func(avatar, hideAgain);
                avatar.show();
            }
        });

        const place = (actor, constraint) => {
            actor.add_constraint(constraint);
            this._undo.push(() => actor.remove_constraint(constraint));
        };
        // the field's top where the design has it, the name above it
        place(prompt, new Place((actor, box) => {
            const [, above] = userWell.get_preferred_height(-1);
            const monitor = Main.layoutManager.primaryMonitor;
            const height = box.y2 - box.y1;
            box.y1 = Math.round(size().fieldTop - above - (inputWell.get_theme_node().get_margin(St.Side.TOP)));
            box.y2 = box.y1 + Math.min(height, monitor.height - box.y1);
        }));
        place(userBox, new Place((actor, box) => {
            box.y1 = Math.round(size().tip + 30 * size().u);
            box.y2 = Math.round(Main.layoutManager.primaryMonitor.height - 56 * size().u);
        }));
        this._undo.push(() => dialog.queue_relayout());

        // centred dots and placeholder; GDM sets the placeholder later
        for (const entry of [password, text]) {
            this._set(entry.clutter_text, 'x_align', Clutter.ActorAlign.CENTER);
            // by its text: its box can be wider
            let watched = null;
            const centre = () => {
                const hint = entry.hint_actor;
                if (!hint)
                    return;
                if (hint !== watched) {
                    watched = hint;
                    this._connect(hint, 'notify::allocation', centre);
                }
                const [ink] = hint.clutter_text.get_layout().get_pixel_extents();
                // the box it has: until the next layout, .width is only the
                // width it would like (GDM sets the same hint after a failure)
                const {x1, x2} = entry.get_allocation_box();
                const at = Math.round((x2 - x1 - ink.width) / 2 - hint.get_allocation_box().x1);
                if (hint.translation_x !== at)
                    hint.translation_x = at;
            };
            this._connect(entry, 'notify::allocation', centre);
            this._connect(entry, 'notify::hint-actor', centre);
            this._connect(entry.clutter_text, 'notify::allocation', centre);
            this._undo.push(() => entry.hint_actor && (entry.hint_actor.translation_x = 0));
        }

        // with focus, the gate's colours grow over the line from its middle
        const line = new St.BoxLayout({
            style_class: 'veloguard-focus-line',
            x_expand: true, y_expand: true, y_align: Clutter.ActorAlign.END,
            scale_x: 0,
        });
        line.set_pivot_point(.5, .5);
        line.add_child(new St.Widget({style_class: 'veloguard-focus-left', x_expand: true}));
        line.add_child(new St.Widget({style_class: 'veloguard-focus-right', x_expand: true}));
        entryArea.add_child(line);
        this._undo.push(() => line.destroy());
        const focus = () => {
            const focused = [password, text].some(e => e.clutter_text.has_key_focus());
            line.ease({scale_x: focused ? 1 : 0, duration: 260, mode: Clutter.AnimationMode.EASE_OUT_CUBIC});
        };
        for (const entry of [password, text]) {
            this._connect(entry.clutter_text, 'key-focus-in', focus);
            this._connect(entry.clutter_text, 'key-focus-out', focus);
        }
        focus();

        // "Log in", right of the line, once something is typed
        const icon = next.icon_name;
        next.label = 'Log in';
        this._undo.push(() => {
            next.icon_name = icon;
            next.visible = true;
        });
        this._set(buttonWell, 'translation_x', 0);
        const outside = () => (buttonWell.translation_x = buttonWell.width + 24 * size().u);
        this._connect(buttonWell, 'notify::width', outside);
        outside();
        const typed = () => {
            next.visible = [password, text].some(e => e.get_parent() && e.text !== '');
            // no caret through the placeholder
            for (const e of [password, text]) {
                if (e.text === '')
                    e.add_style_class_name('veloguard-empty');
                else
                    e.remove_style_class_name('veloguard-empty');
            }
        };
        for (const entry of [password, text]) {
            this._connect(entry.clutter_text, 'text-changed', typed);
            this._connect(entry, 'notify::parent', typed);
        }
        typed();
    }

    // the top bar says "en"; like the other layout indicators, say "EN". Only
    // a nicety: without it the screen is whole, so nothing is required here
    _capitalLayout(container) {
        if (!container)
            return;
        const capital = label => {
            if (!(label instanceof St.Label))
                return;
            const set = () => {
                const upper = label.text.toUpperCase();
                if (label.text !== upper)
                    label.text = upper;
            };
            const id = label.connect('notify::text', set);
            // the indicator throws its labels away when the layouts change
            let alive = true;
            label.connect('destroy', () => (alive = false));
            this._undo.push(() => {
                if (alive) {
                    label.disconnect(id);
                    label.text = label.text.toLowerCase();
                }
            });
            set();
        };
        container.get_children().forEach(capital);
        this._connect(container, 'child-added', (_, child) => capital(child));
    }

    // --- what the gate answers to ---------------------------------------------
    _follow(gate, {dialog, prompt, userBox, password, verifier, entryArea}) {
        const typed = () => gate.typed(password.get_parent() ? password.clutter_text.text.length : 0);
        this._connect(password.clutter_text, 'text-changed', typed);
        this._connect(password, 'notify::parent', typed);

        const status = () => {
            const now = prompt.verificationStatus;
            const checking = now === AuthPromptStatus.VERIFICATION_IN_PROGRESS;
            gate.checking(checking);
            this._dim(password, checking);
            if (now === AuthPromptStatus.VERIFICATION_SUCCEEDED) {
                gate.open();
                prompt.ease({opacity: 0, duration: 200});
            }
        };
        this._connect(prompt, 'notify::verification-status', status);
        this._connect(verifier, 'verification-failed', () => {
            gate.checking(false);
            this._dim(password, false);
            // the gate jolts, so the field stays put: GDM's own shake of it,
            // begun just before this, is stopped (on a slow machine it was
            // seen to leave the field far off the screen)
            entryArea.remove_all_transitions();
            entryArea.translation_x = 0;
            gate.wrong();
        });
        this._undo.push(() => {
            password.opacity = 255;
            prompt.opacity = 255;
        });

        // no seam through the list of people
        const list = () => gate.listShown(userBox.visible);
        this._connect(userBox, 'notify::visible', list);
        list();
    }

    _dim(entry, dimmed) {
        entry.opacity = dimmed ? 115 : 255;
    }

    // a minute without a key or the mouse: everything steps back, under a veil
    // of night. (Fading the shield itself would show the stage behind it, which
    // nothing clears.)
    _watchIdle(group, gate) {
        const monitor = global.backend.get_core_idle_monitor();
        let veils = [], active = 0;
        const clear = () => veils.splice(0).forEach(veil => veil.destroy());
        const fade = (opacity, duration, onComplete) => veils.forEach(veil =>
            veil.ease({opacity, duration, onComplete}));
        const back = () => {
            fade(0, 200, clear);
            gate.rest(false);
        };
        const idle = monitor.add_idle_watch(IDLE_MS, () => {
            clear();
            veils = Main.layoutManager.monitors.map(({x, y, width, height}) => {
                const veil = new St.Widget({
                    x, y, width, height, opacity: 0, reactive: false,
                    style: 'background-color: #070a16;',
                });
                group.add_child(veil);
                return veil;
            });
            fade(199, 2000);    // 22 % of everything is left
            gate.rest(true);
            active = monitor.add_user_active_watch(() => {
                active = 0;
                back();
            });
        });
        this._undo.push(() => {
            monitor.remove_watch(idle);
            if (active)
                monitor.remove_watch(active);
            clear();
        });
    }

    // the list of people: names alone, centred, one under the other
    _people({users, userBox, notListed}) {
        const dress = item => {
            item._userWidget?._avatar?.hide();
            item._userWidget?.set_x_align(Clutter.ActorAlign.CENTER);
            item.x_align = Clutter.ActorAlign.CENTER;
        };
        const items = () => users.get_child().get_children();
        items().forEach(dress);
        this._connect(users, 'item-added', (_, item) => dress(item));
        this._undo.push(() => items().forEach(item => {
            item._userWidget?._avatar?.show();
            item.x_align = Clutter.ActorAlign.FILL;
        }));
        this._set(notListed, 'x_align', Clutter.ActorAlign.CENTER);
        // as high as its names, from under the shield down
        this._set(userBox, 'y_align', Clutter.ActorAlign.START);
    }

    // with exactly one account, go straight to its password, this first time
    _singleUser(dialog) {
        let tries = 50;
        const look = () => {
            if (!dialog._userListLoaded || !dialog._userManager?.is_loaded) {
                if (--tries > 0)
                    this._later(200, look);
                return;
            }
            // accounts may still be loading one by one
            this._later(300, () => {
                const box = dialog._userList.get_child();
                if (dialog._userList.numItems() === 1 && dialog._userSelectionBox.visible)
                    box.get_first_child().emit('activate');
            });
        };
        look();
    }
}
