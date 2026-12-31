//! The finished installation as a timeline: every step in one line, its bar as
//! long as it took and beginning where the one before it ended. It plays once,
//! the whole installation in a second.

use crate::{look, shield, StepRow};
use gtk::prelude::*;
use gtk::{cairo, glib};
use gtk4 as gtk;
use std::cell::Cell;
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;

const PLAYS: f64 = 1.1;

/// Where each step begins and ends, as parts of the whole
fn spans(took: &[f64], total: f64) -> Vec<(f64, f64)> {
    let total = total.max(took.iter().sum()).max(f64::MIN_POSITIVE);
    let mut at = 0.0;
    took.iter()
        .map(|t| {
            let from = at;
            at += t;
            (from / total, at / total)
        })
        .collect()
}

/// A bar from x0 to x1: at least two pixels, so that no step is without one
fn bar(cr: &cairo::Context, x0: f64, x1: f64, width: f64, h: f64) {
    let x1 = x1.max(x0 + 2.0).min(width);
    let x0 = x0.min(x1 - 2.0);
    let r = (h / 2.0).min((x1 - x0) / 2.0).min(3.0);
    cr.new_sub_path();
    cr.arc(x1 - r, r, r, -FRAC_PI_2, 0.0);
    cr.arc(x1 - r, h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x0 + r, h - r, r, FRAC_PI_2, PI);
    cr.arc(x0 + r, r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
    let _ = cr.fill();
}

/// Turns the list of steps into the timeline
pub fn show(steps: &gtk::Box, rows: &[StepRow], total: f64) {
    look::set_class(steps, "vg-finished", true);
    let took: Vec<f64> = rows.iter().map(|r| r.took.get()).collect();
    let longest = took.iter().copied().fold(0.0, f64::max);
    let played = Rc::new(Cell::new(if shield::animated() { 0.0 } else { 1.0 }));
    // every bar on the same scale: names as wide as the longest, seconds too
    let [names, seconds] = [(); 2].map(|()| gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal));
    let mut bars = vec![];
    for ((row, took), (from, to)) in rows.iter().zip(&took).zip(spans(&took, total)) {
        let area = gtk::DrawingArea::new();
        area.add_css_class("vg-span");
        area.set_hexpand(true);
        area.set_valign(gtk::Align::Center);
        let (color, played) = (if *took == longest { shield::CYAN } else { shield::ELECTRIC }, played.clone());
        area.set_draw_func(move |_, cr, w, h| {
            let (w, h) = (f64::from(w), f64::from(h));
            // a hairline carries the eye from the name to the seconds
            cr.set_source_rgba(0.89, 0.914, 1.0, 0.09);
            cr.rectangle(0.0, (h / 2.0).floor(), w, 1.0);
            let _ = cr.fill();
            if played.get() > from || played.get() >= 1.0 {
                cr.set_source_rgb(color.0, color.1, color.2);
                bar(cr, from * w, to.min(played.get()) * w, w, h);
            }
        });
        names.add_widget(&row.name);
        seconds.add_widget(&row.secs);
        row.one_line(&area, *took == longest);
        bars.push(area);
    }
    let began = Cell::new(None);
    steps.add_tick_callback(move |steps, clock| {
        let now = clock.frame_time() as f64 / 1e6;
        let t = (now - began.get().unwrap_or(now)) / PLAYS;
        if began.get().is_none() {
            began.set(Some(now));
        }
        if played.get() >= 1.0 {
            look::repaint(steps);
            return glib::ControlFlow::Break;
        }
        // slow, fast, slow
        let t = t.clamp(0.0, 1.0);
        played.set(t * t * (3.0 - 2.0 * t));
        bars.iter().for_each(|b| b.queue_draw());
        glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_begins_where_the_one_before_it_ended() {
        let s = spans(&[1.0, 0.0, 3.0], 5.0);
        assert_eq!(s, [(0.0, 0.2), (0.2, 0.2), (0.2, 0.8)]); // the last fifth: between the steps
        // rounded seconds may add up to more than the clock's
        assert_eq!(spans(&[2.0, 2.0], 3.9)[1].1, 1.0);
        assert_eq!(spans(&[0.0], 0.0), [(0.0, 0.0)]);
    }
}
