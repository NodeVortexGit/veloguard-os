//! The lock of the login screen's gate, drawn from desktop/art/logo.py's curves
//! (in its units): two halves of a shield and the network of six nodes between
//! them. Each answered page lights a node; the installation brings the halves
//! together.

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{cairo, glib};
use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;

/// How far apart the halves stand while the questions are answered
pub const OPEN: f64 = 40.0;
/// … and after an installation that failed
const JOLTED: f64 = 14.0;
/// Seconds: a change of state, the jolt's way out, the light down the seam,
/// one turn of the light around the ring
const EASE: f64 = 0.35;
const OUT: f64 = 0.09;
const FLASH: f64 = 0.9;
const TURN: f64 = 2.6;

pub type Rgb = (f64, f64, f64);
const fn rgb(c: u32) -> Rgb {
    ((c >> 16) as f64 / 255.0, ((c >> 8) & 255) as f64 / 255.0, (c & 255) as f64 / 255.0)
}
const BLUE: [Rgb; 3] = [rgb(0x5fe3ff), rgb(0x1b9bff), rgb(0x0b5fd0)];
const ORANGE: [Rgb; 3] = [rgb(0xffc04a), rgb(0xff8a1c), rgb(0xf0560a)];
const BASE: Rgb = rgb(0x0b1728);
const WHITE: Rgb = rgb(0xffffff);
const ICE: Rgb = rgb(0xe3e9ff);
pub const ELECTRIC: Rgb = rgb(0x4f7cff);
pub const CYAN: Rgb = rgb(0x3ad7ff);
const EMBER: Rgb = rgb(0xff8a3d);

fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t)
}

fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

#[derive(Clone, Copy)]
struct Tween {
    from: f64,
    to: f64,
    since: f64,
}

impl Tween {
    fn still(v: f64) -> Self {
        Tween { from: v, to: v, since: 0.0 }
    }
    fn at(&self, now: f64) -> f64 {
        self.from + (self.to - self.from) * ease_out((now - self.since) / EASE)
    }
    fn aim(&mut self, to: f64, now: f64) {
        if to != self.to {
            *self = Tween { from: self.at(now), to, since: now };
        }
    }
    fn settled(&self, now: f64) -> bool {
        self.from == self.to || now - self.since >= EASE
    }
}

struct State {
    gap: Tween,
    lit: Tween,
    ember: Tween,
    /// the halves thrown apart: from where, and when
    jolt: Option<(f64, f64)>,
    /// the flash waits for the halves to meet
    flash_due: bool,
    flash: Option<f64>,
    running: Option<f64>,
    ticking: bool,
    drawn: f64,
}

/// What one picture shows
struct Frame {
    gap: f64,
    lit: f64,
    ember: f64,
    flash: f64,
    /// where the running light is, 0 to 1 around the ring
    light: Option<f64>,
}

impl State {
    fn gap_at(&self, now: f64) -> f64 {
        let Some((from, since)) = self.jolt else { return self.gap.at(now) };
        let (t, peak) = (now - since, from.max(JOLTED) + 6.0);
        if t < OUT {
            from + (peak - from) * ease_out(t / OUT)
        } else {
            peak + (JOLTED - peak) * ease_out((t - OUT) / EASE)
        }
    }

    fn frame(&self, now: f64) -> Frame {
        Frame {
            gap: self.gap_at(now),
            lit: self.lit.at(now),
            ember: self.ember.at(now),
            flash: self.flash.map_or(0.0, |s| (1.0 - (now - s) / FLASH).max(0.0)),
            light: self.running.map(|s| ((now - s) / TURN).fract()),
        }
    }

    fn settled(&self, now: f64) -> bool {
        self.gap.settled(now)
            && self.lit.settled(now)
            && self.ember.settled(now)
            && self.jolt.is_none_or(|(_, s)| now - s >= OUT + EASE)
            && self.flash.is_none_or(|s| now - s >= FLASH)
            && !self.flash_due
            && self.running.is_none()
    }
}

fn now() -> f64 {
    glib::monotonic_time() as f64 / 1e6
}

pub fn animated() -> bool {
    gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

#[derive(Clone)]
pub struct Shield {
    pub area: gtk::DrawingArea,
    state: Rc<RefCell<State>>,
}

impl Shield {
    pub fn new() -> Self {
        let state = Rc::new(RefCell::new(State {
            gap: Tween::still(OPEN),
            lit: Tween::still(0.0),
            ember: Tween::still(0.0),
            jolt: None,
            flash_due: false,
            flash: None,
            running: None,
            ticking: false,
            drawn: 0.0,
        }));
        let area = gtk::DrawingArea::new();
        area.add_css_class("vg-shield");
        let s = state.clone();
        area.set_draw_func(move |_, cr, w, h| paint(cr, w as f64, h as f64, &s.borrow().frame(now())));
        Shield { area, state }
    }

    /// How many of the six nodes are lit
    pub fn set_lit(&self, nodes: usize) {
        self.change(|s, now| s.lit.aim(nodes as f64, now));
    }

    pub fn set_gap(&self, units: f64) {
        self.change(|s, now| s.gap.aim(units, now));
    }

    /// The installation is at work: a small light travels around the ring
    pub fn set_running(&self, running: bool) {
        self.change(|s, now| s.running = running.then_some(now));
    }

    /// Done: the halves meet and light runs down the seam
    pub fn join(&self) {
        self.change(|s, now| {
            s.running = None;
            s.gap.aim(0.0, now);
            s.flash_due = true;
        });
    }

    /// It failed: the halves jolt apart and the links turn ember
    pub fn jolt(&self) {
        self.change(|s, now| {
            let from = s.gap_at(now);
            s.running = None;
            s.gap = Tween::still(JOLTED);
            s.jolt = Some((from, now));
            s.ember.aim(1.0, now);
        });
    }

    /// Back to the questions
    pub fn reset(&self) {
        self.change(|s, now| {
            let from = s.gap_at(now);
            s.gap = Tween { from, to: OPEN, since: now };
            s.jolt = None;
            s.flash_due = false;
            s.flash = None;
            s.running = None;
            s.ember.aim(0.0, now);
        });
    }

    /// Change the state and move there: eased by a tick callback that leaves
    /// once nothing moves, or at once if the desktop wants no animations
    fn change(&self, f: impl FnOnce(&mut State, f64)) {
        let start = {
            let mut s = self.state.borrow_mut();
            f(&mut s, now());
            if !animated() {
                let State { gap, lit, ember, .. } = &mut *s;
                for t in [gap, lit, ember] {
                    t.from = t.to;
                }
                s.jolt = None;
                s.flash_due = false;
                s.flash = None;
                s.running = None;
            }
            let start = !s.ticking && !s.settled(now());
            s.ticking |= start;
            start
        };
        self.area.queue_draw();
        if !start {
            return;
        }
        let state = self.state.clone();
        self.area.add_tick_callback(move |area, _| {
            let now = now();
            let mut s = state.borrow_mut();
            // thirty pictures a second are plenty
            if now - s.drawn < 0.032 {
                return glib::ControlFlow::Continue;
            }
            s.drawn = now;
            if s.flash_due && s.gap.settled(now) {
                s.flash_due = false;
                s.flash = Some(now);
            }
            area.queue_draw();
            if s.settled(now) {
                s.ticking = false;
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }
}

/// Half the shield's outline at scale k (1: the outer edge); side -1 left, 1 right
fn half(cr: &cairo::Context, k: f64, side: f64) {
    let x = side * k;
    cr.move_to(0.0, -104.0 * k);
    cr.curve_to(26.0 * x, -82.0 * k, 58.0 * x, -71.0 * k, 94.0 * x, -69.0 * k);
    cr.curve_to(97.0 * x, -5.0 * k, 76.0 * x, 62.0 * k, 0.0, 108.0 * k);
    cr.close_path();
}

// cairo's errors stick to its context: a failed fill just leaves the shape out
fn fill(cr: &cairo::Context, c: Rgb, alpha: f64) {
    cr.set_source_rgba(c.0, c.1, c.2, alpha);
    let _ = cr.fill();
}

fn gradient(cr: &cairo::Context, colors: [Rgb; 3], from: (f64, f64), to: (f64, f64)) {
    let g = cairo::LinearGradient::new(from.0, from.1, to.0, to.1);
    for (i, c) in colors.iter().enumerate() {
        g.add_color_stop_rgb(i as f64 / 2.0, c.0, c.1, c.2);
    }
    let _ = cr.set_source(&g);
    let _ = cr.fill();
}

fn disc(cr: &cairo::Context, at: (f64, f64), r: f64, c: Rgb, alpha: f64) {
    cr.arc(at.0, at.1, r, 0.0, 2.0 * PI);
    fill(cr, c, alpha);
}

fn line(cr: &cairo::Context, a: (f64, f64), b: (f64, f64), width: f64, c: Rgb, alpha: f64) {
    cr.set_line_width(width);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.move_to(a.0, a.1);
    cr.line_to(b.0, b.1);
    cr.set_source_rgba(c.0, c.1, c.2, alpha);
    let _ = cr.stroke();
}

/// A link or a node's ring: dim ice, white once lit, ember after a failure
fn wire(on: f64, ember: f64) -> (Rgb, f64) {
    (mix(mix(ICE, WHITE, on), EMBER, ember), 0.28 + 0.72 * on)
}

fn paint(cr: &cairo::Context, width: f64, height: f64, f: &Frame) {
    // room for the halves fully apart, so the shield keeps its size
    let scale = (width / (212.0 + OPEN + 8.0)).min(height / 216.0);
    cr.translate(width / 2.0, height / 2.0 - 2.0 * scale);
    cr.scale(scale, scale);
    let dx = f.gap / 2.0;

    for side in [-1.0, 1.0] {
        let left = side < 0.0;
        let _ = cr.save();
        cr.translate(side * dx, 0.0);
        half(cr, 1.0, side);
        if left {
            gradient(cr, BLUE, (-90.0, -90.0), (-10.0, 100.0));
        } else {
            gradient(cr, ORANGE, (10.0, -90.0), (90.0, 60.0));
        }
        half(cr, 0.86, side);
        fill(cr, if left { rgb(0x0a1424) } else { rgb(0x0d1a2e) }, 1.0);
        // its side of the V
        cr.move_to(side * 72.0, -44.0);
        cr.line_to(side * 72.0, -18.0);
        cr.line_to(0.0, 86.0);
        cr.line_to(0.0, 52.0);
        cr.line_to(side * 50.0, -26.0);
        cr.close_path();
        let v = if left { [BLUE[1], ORANGE[1], ORANGE[0]] } else { [BLUE[0], ORANGE[1], ORANGE[2]] };
        gradient(cr, v, (0.0, -44.0), (0.0, 86.0));
        // and of the hexagon's ground
        let from = if left { PI / 2.0 } else { -PI / 2.0 };
        cr.arc(0.0, -18.0, 41.0, from, from + PI);
        cr.close_path();
        fill(cr, BASE, 1.0);
        let _ = cr.restore();
    }

    // the six nodes, clockwise from the top; those on a side go with their half
    let core = (0.0, -18.0);
    let nodes: [(f64, f64); 6] = std::array::from_fn(|i| {
        let a = PI / 3.0 * i as f64;
        let shift = match i {
            1 | 2 => dx,
            4 | 5 => -dx,
            _ => 0.0,
        };
        (46.0 * a.sin() + shift, -18.0 - 46.0 * a.cos())
    });
    let level = |i: usize| (f.lit - i as f64).clamp(0.0, 1.0);
    let part = |n: (f64, f64), t: f64| (core.0 + (n.0 - core.0) * t, core.1 + (n.1 - core.1) * t);
    for i in 0..6 {
        let j = (i + 1) % 6;
        let (c, a) = wire(level(i).min(level(j)), f.ember);
        line(cr, nodes[i], nodes[j], 4.6, c, a);
        let (c, a) = wire(level(i), f.ember);
        line(cr, part(nodes[i], 0.74), part(nodes[i], 0.36), 4.6, c, a);
    }

    // after the seam's light, the lit cores swell once
    let passed = 1.0 - f.flash;
    let pulse = if f.flash > 0.0 { (PI * (passed / 0.6).min(1.0)).sin() } else { 0.0 };
    for (i, &at) in nodes.iter().enumerate() {
        let tint = [ELECTRIC, EMBER, EMBER, ELECTRIC, CYAN, CYAN][i];
        let on = level(i);
        disc(cr, at, 9.5, BASE, 1.0);
        let (c, a) = wire(on, f.ember);
        disc(cr, at, 9.5, c, a);
        disc(cr, at, 4.9 * (1.0 + 0.6 * pulse * on), mix(BASE, tint, on * (0.4 + 0.6 * pulse)), 1.0);
    }
    disc(cr, core, 9.5 * (1.0 + 0.35 * pulse), WHITE, 1.0);

    if let Some(turn) = f.light {
        let along = turn * 6.0;
        let (i, t) = (along as usize % 6, along.fract());
        let (a, b) = (nodes[i], nodes[(i + 1) % 6]);
        let at = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        disc(cr, at, 11.0, CYAN, 0.22);
        disc(cr, at, 7.5, CYAN, 0.45);
        disc(cr, at, 4.6, CYAN, 1.0);
    }

    if f.flash > 0.0 {
        let tip = (0.0, -104.0 + 212.0 * ease_out(passed / 0.4));
        let top = (0.0, -104.0);
        line(cr, top, tip, 16.0, CYAN, 0.18 * f.flash);
        line(cr, top, tip, 7.0, CYAN, 0.5 * f.flash);
        line(cr, top, tip, 2.4, WHITE, f.flash);
    }
}
