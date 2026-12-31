//! How the installer looks: the login screen's colours and faces, the size
//! that grows with the window, and the few widgets built more than once.
//! Every class is ours (vg-), so the desktop's theme has no say.

use crate::shield::Shield;
use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use gtk::subclass::prelude::*;
use std::cell::Cell;

/// The window the layout was drawn for, and its text size there
pub const SIZE: (i32, i32) = (980, 640);
const FONT: f64 = 14.0;

// night #070a16, deep #0b1030, ice #e3e9ff, electric #4f7cff, cyan #3ad7ff,
// ember #ff8a3d, green #5ef0b0. Sizes in em; hairlines in px.
const CSS: &str = r#"
window.vg-window, window.vg-window:backdrop { background: #070a16; color: #e3e9ff; }
window.vg-window.vg-again, window.vg-window.vg-again:backdrop { background: #070a17; } /* repaint() */
window.vg-window headerbar { background: #070a16; color: #e3e9ff; border: none; box-shadow: none; }

.vg-side { min-width: 19em; padding: 1em; border-right: 1px solid alpha(#e3e9ff, .08);
  background: linear-gradient(to bottom, #070a16, #0b1030); }
.vg-shield { min-height: 17em; }
.vg-names { padding: 1.4em 0 0 1.6em; border-spacing: .6em; }
.vg-name { border-spacing: .8em; color: alpha(#e3e9ff, .62); }
.vg-name.vg-now { color: #e3e9ff; font-weight: bold; }
.vg-dot { min-width: .5em; min-height: .5em; border-radius: 1em; border: 1px solid alpha(#e3e9ff, .25); }
.vg-dot.vg-answered { background: #e3e9ff; border-color: #e3e9ff; }
.vg-dot.vg-electric.vg-answered { background: #4f7cff; border-color: #4f7cff; }
.vg-dot.vg-ember.vg-answered { background: #ff8a3d; border-color: #ff8a3d; }
.vg-dot.vg-cyan.vg-answered { background: #3ad7ff; border-color: #3ad7ff; }

.vg-right { padding: 3.2em 2.6em 1.8em; }
.vg-page { border-spacing: 1.2em; padding: 3px; }
.vg-nav { border-spacing: .8em; padding: 1em 3px 3px; }
.vg-title { font-family: "JetBrainsMono Nerd Font", monospace; font-weight: 800; font-size: 1.7em; }
.vg-mono { font-family: "JetBrainsMono Nerd Font", monospace; }
.vg-muted { color: alpha(#e3e9ff, .62); }
.vg-error { color: #ff8a3d; }
.vg-form { border-spacing: 1em .9em; }
.vg-flabel { min-width: 10em; color: alpha(#e3e9ff, .62); }
.vg-flabel.vg-top { padding-top: .35em; }
.vg-hint { font-size: .93em; }
.vg-stack { border-spacing: .4em; }

entry.vg-field, dropdown.vg-drop > button, .vg-textbox {
  background: alpha(#e3e9ff, .07); color: #e3e9ff; border: 1px solid alpha(#e3e9ff, .12);
  border-radius: .64em; box-shadow: none; outline: none; }
entry.vg-field, dropdown.vg-drop > button { min-height: 2.5em; padding: 0 .8em; font-weight: normal; }
entry.vg-field:hover, dropdown.vg-drop > button:hover, .vg-textbox:hover { background: alpha(#e3e9ff, .11); }
entry.vg-field:focus-within, dropdown.vg-drop > button:focus, .vg-textbox:focus-within {
  border-color: #4f7cff; box-shadow: 0 0 0 2px alpha(#4f7cff, .35); outline: none; }
entry.vg-field > text { caret-color: #3ad7ff; }
entry.vg-field > text > placeholder { color: alpha(#e3e9ff, .45); }
entry.vg-field selection, .vg-textbox selection { background: #4f7cff; color: #ffffff; }
entry.vg-field image { color: alpha(#e3e9ff, .62); -gtk-icon-size: 1.15em; }
dropdown.vg-drop arrow { color: alpha(#e3e9ff, .62); -gtk-icon-size: 1.15em; }
.vg-textbox { padding: .5em .8em; min-height: 4.5em; }
.vg-textbox textview, .vg-textbox textview > text { background: transparent; color: #e3e9ff; caret-color: #3ad7ff; }

dropdown.vg-drop popover > contents { background: #0b1030; color: #e3e9ff; padding: .4em;
  border: 1px solid alpha(#e3e9ff, .12); border-radius: .64em; box-shadow: 0 .4em 1.4em alpha(#000000, .5); }
dropdown.vg-drop popover > arrow { background: #0b1030; border-color: alpha(#e3e9ff, .12); }
dropdown.vg-drop popover .dropdown-searchbar { border: none; padding: 0 0 .4em; }
dropdown.vg-drop popover entry { background: alpha(#e3e9ff, .07); color: #e3e9ff; min-height: 2.3em;
  border: 1px solid alpha(#e3e9ff, .12); border-radius: .5em; box-shadow: none; outline: none; }
dropdown.vg-drop popover entry:focus-within { border-color: #4f7cff; box-shadow: 0 0 0 2px alpha(#4f7cff, .35); }
dropdown.vg-drop popover entry image { color: alpha(#e3e9ff, .62); }
dropdown.vg-drop popover listview { background: transparent; color: #e3e9ff; }
dropdown.vg-drop popover listview > row { min-height: 2em; padding: 0 .7em; border-radius: .5em;
  background: transparent; color: #e3e9ff; outline: none; box-shadow: none; }
dropdown.vg-drop popover listview > row:hover { background: alpha(#e3e9ff, .11); }
dropdown.vg-drop popover listview > row:selected { background: alpha(#4f7cff, .28); }
dropdown.vg-drop popover listview > row:focus { box-shadow: inset 0 0 0 2px alpha(#4f7cff, .6); }

button.vg-button { background: transparent; color: #e3e9ff; border: 1px solid transparent;
  border-radius: .64em; box-shadow: none; outline: none; text-shadow: none;
  min-height: 2.4em; padding: 0 1.4em; font-weight: normal; }
button.vg-button:hover { background: alpha(#e3e9ff, .11); }
button.vg-button.vg-primary { background: #3ad7ff; color: #070a16; font-weight: bold; }
button.vg-button.vg-primary:hover { background: #6ee2ff; }
button.vg-button.vg-erase { background: #ff8a3d; color: #070a16; font-weight: bold; }
button.vg-button.vg-erase:hover { background: #ffa264; }
button.vg-button:focus { border-color: #4f7cff; box-shadow: 0 0 0 2px alpha(#4f7cff, .35); }
button.vg-button.vg-primary:focus, button.vg-button.vg-erase:focus {
  border-color: #070a16; box-shadow: 0 0 0 2px #4f7cff; }

checkbutton.vg-check, checkbutton.vg-disk { color: #e3e9ff; border: 1px solid transparent;
  border-radius: .64em; outline: none; border-spacing: .7em; }
checkbutton.vg-check { padding: .25em .4em; }
checkbutton.vg-check > check, checkbutton.vg-disk > radio {
  min-width: 1em; min-height: 1em; padding: .1em; -gtk-icon-size: .9em;
  background: alpha(#e3e9ff, .07); border: 1px solid alpha(#e3e9ff, .3); box-shadow: none; color: transparent; }
checkbutton.vg-check > check { border-radius: .3em; }
checkbutton.vg-disk > radio { border-radius: 1em; }
checkbutton.vg-check > check:checked, checkbutton.vg-disk > radio:checked {
  background: #4f7cff; border-color: #4f7cff; color: #ffffff; }
checkbutton.vg-check:hover, checkbutton.vg-disk:hover { background: alpha(#e3e9ff, .07); }
checkbutton.vg-disk { padding: .7em .9em; border-color: alpha(#e3e9ff, .12); }
checkbutton.vg-disk.vg-picked { background: alpha(#4f7cff, .12); border-color: #4f7cff; }
checkbutton.vg-check:focus, checkbutton.vg-disk:focus {
  border-color: #4f7cff; box-shadow: 0 0 0 2px alpha(#4f7cff, .35); }
checkbutton.vg-disk:disabled { filter: opacity(.45); }
.vg-row { border-spacing: 1em; }
.vg-dname { min-width: 6.5em; }

.vg-clock { font-family: "JetBrainsMono Nerd Font", monospace; font-weight: 800; font-size: 5em; }
.vg-unit { font-family: "JetBrainsMono Nerd Font", monospace; font-weight: 800; font-size: 2.5em;
  color: alpha(#e3e9ff, .62); }
progressbar.vg-line > trough { min-height: 4px; background: alpha(#e3e9ff, .1); border: none;
  border-radius: 2px; box-shadow: none; }
progressbar.vg-line > trough > progress { min-height: 4px; margin: 0; background: #3ad7ff; border: none;
  border-radius: 2px; box-shadow: none; }
.vg-log { min-height: 7em; }
.vg-steps { border-spacing: .35em; }
.vg-list.vg-scrolls { padding-right: .9em; }
.vg-list.vg-finished { border-spacing: .12em; }
.vg-span { min-height: .45em; }
.vg-longest .vg-mono { color: #e3e9ff; }
.vg-next { margin-left: 1.9em; }
.vg-step { border-spacing: .8em; }
.vg-tick { min-width: 1em; color: #5ef0b0; font-weight: bold; }
.vg-tick.vg-error { color: #ff8a3d; }
.vg-note { font-size: .93em; padding-left: 1.95em; }
.vg-warning { color: #ffc04a; }

.vg-window scrollbar { background: transparent; border: none; box-shadow: none; }
.vg-window scrollbar slider { background: alpha(#e3e9ff, .25); border: none; }
"#;

/// A label that wraps, left-aligned; `class` may be empty
pub fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_wrap(true);
    l.set_wrap_mode(pango::WrapMode::WordChar);
    if !class.is_empty() {
        l.add_css_class(class);
    }
    l
}

pub fn boxed(orientation: gtk::Orientation, class: &str) -> gtk::Box {
    let b = gtk::Box::new(orientation, 0);
    b.add_css_class(class);
    b
}

pub fn button(text: &str, class: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("vg-button");
    if !class.is_empty() {
        b.add_css_class(class);
    }
    b
}

pub fn check(text: &str) -> gtk::CheckButton {
    let c = gtk::CheckButton::with_label(text);
    c.add_css_class("vg-check");
    c.set_halign(gtk::Align::Start);
    c
}

pub fn dropdown(items: &[&str], selected: u32) -> gtk::DropDown {
    let d = gtk::DropDown::from_strings(items);
    d.add_css_class("vg-drop");
    d.set_selected(selected);
    d
}

pub fn entry() -> gtk::Entry {
    let e = gtk::Entry::new();
    e.add_css_class("vg-field");
    e.set_activates_default(true);
    e
}

pub fn password(hint: &str) -> gtk::PasswordEntry {
    let e = gtk::PasswordEntry::new();
    e.add_css_class("vg-field");
    e.set_show_peek_icon(true);
    e.set_activates_default(true);
    if !hint.is_empty() {
        e.set_placeholder_text(Some(hint));
    }
    e
}

/// A grid of labels and their fields
pub struct Form {
    pub grid: gtk::Grid,
    rows: Cell<i32>,
}

impl Form {
    pub fn new() -> Self {
        let grid = gtk::Grid::new();
        grid.add_css_class("vg-form");
        Form { grid, rows: Cell::new(0) }
    }

    /// Adds a row and returns its label and the field's holder
    pub fn add(&self, text: &str, field: &impl IsA<gtk::Widget>) -> (gtk::Label, gtk::Box) {
        let l = label(text, "vg-flabel");
        l.set_xalign(1.0);
        l.set_mnemonic_widget(Some(field));
        let holder = clamp(field, 26.0, false);
        holder.set_hexpand(true);
        let row = self.rows.replace(self.rows.get() + 1);
        self.grid.attach(&l, 0, row, 1, 1);
        self.grid.attach(&holder, 1, row, 1, 1);
        (l, holder)
    }
}

/// `child`, never wider than `max_em` times the text size; `centred` in what's left
pub fn clamp(child: &impl IsA<gtk::Widget>, max_em: f64, centred: bool) -> gtk::Box {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let layout: Clamp = glib::Object::new();
    layout.imp().max_em.set(max_em);
    layout.imp().centred.set(centred);
    holder.set_layout_manager(Some(layout));
    holder.append(child);
    holder
}

mod imp {
    use gtk4 as gtk;
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use gtk::{glib, graphene, gsk, pango};
    use std::cell::Cell;

    #[derive(Default)]
    pub struct Clamp {
        pub max_em: Cell<f64>,
        pub centred: Cell<bool>,
    }

    impl Clamp {
        fn max(&self, widget: &gtk::Widget) -> i32 {
            // the CSS sets the text size in px: that is 1em
            let em = widget.pango_context().font_description().map_or(0, |d| d.size()) as f64 / pango::SCALE as f64;
            (self.max_em.get() * em) as i32
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Clamp {
        const NAME: &'static str = "VgClamp";
        type Type = super::Clamp;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Clamp {}

    impl LayoutManagerImpl for Clamp {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, widget: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = widget.first_child().filter(|c| c.should_layout()) else { return (0, 0, -1, -1) };
            if orientation == gtk::Orientation::Horizontal {
                let (min, natural, ..) = child.measure(orientation, for_size);
                return (min, natural.min(self.max(widget)).max(min), -1, -1);
            }
            let width = if for_size < 0 {
                for_size
            } else {
                for_size.min(self.max(widget)).max(child.measure(gtk::Orientation::Horizontal, -1).0)
            };
            child.measure(orientation, width)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, baseline: i32) {
            let Some(child) = widget.first_child().filter(|c| c.should_layout()) else { return };
            let wide = width.min(self.max(widget)).max(child.measure(gtk::Orientation::Horizontal, -1).0);
            let x = if self.centred.get() { (width - wide).max(0) / 2 } else { 0 };
            let at = gsk::Transform::new().translate(&graphene::Point::new(x as f32, 0.0));
            child.allocate(wide, height, baseline, Some(at));
        }
    }
}

glib::wrapper! {
    pub struct Clamp(ObjectSubclass<imp::Clamp>) @extends gtk::LayoutManager;
}

/// How much bigger than drawn everything is in a window of this size
fn scale_for(width: i32, height: i32) -> f64 {
    let raw = (width as f64 / SIZE.0 as f64).min(height as f64 / SIZE.1 as f64);
    ((raw * 20.0).round() / 20.0).clamp(1.0, 2.25)
}

/// Dresses the window and lets all of it grow with its size (a TV shows it
/// full screen, and from the sofa)
pub fn dress(win: &gtk::Window) {
    win.add_css_class("vg-window");
    if let Some(s) = gtk::Settings::default() {
        s.set_gtk_application_prefer_dark_theme(true);
    }
    let css = gtk::CssProvider::new();
    if let Some(d) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&d, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    let load = move |k: f64| css.load_from_string(&format!("window.vg-window {{ font-size: {}px; }}{CSS}", FONT * k));
    load(1.0);
    let at = std::rc::Rc::new((Cell::new(1.0), load));
    win.connect_realize(move |win| {
        let Some(surface) = win.surface() else { return };
        let (at, win) = (at.clone(), win.downgrade());
        surface.connect_layout(move |_, _, _| {
            let (at, win) = (at.clone(), win.clone());
            // after GTK has laid the window out: its size without the shadows
            glib::idle_add_local_once(move || {
                let Some(win) = win.upgrade() else { return };
                let k = scale_for(win.width(), win.height());
                // only a new size restyles: restyling lays out again
                if at.0.replace(k) != k {
                    at.1(k);
                }
            });
        });
    });
}

/// The left panel: the shield, and under it where you are
#[derive(Clone)]
pub struct Side {
    pub panel: gtk::Box,
    pub shield: Shield,
    names: Vec<(gtk::Box, gtk::Box)>,
}

impl Side {
    pub fn new(pages: &[&str]) -> Self {
        let panel = boxed(gtk::Orientation::Vertical, "vg-side");
        panel.set_hexpand(false);
        let shield = Shield::new();
        panel.append(&shield.area);
        let list = boxed(gtk::Orientation::Vertical, "vg-names");
        let names = pages
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let row = boxed(gtk::Orientation::Horizontal, "vg-name");
                let dot = boxed(gtk::Orientation::Horizontal, "vg-dot");
                // the tint of the page's node on the shield; the last page has none
                if i < 6 {
                    dot.add_css_class(["vg-electric", "vg-ember", "vg-ember", "vg-electric", "vg-cyan", "vg-cyan"][i]);
                }
                dot.set_valign(gtk::Align::Center);
                row.append(&dot);
                row.append(&label(name, ""));
                list.append(&row);
                (row, dot)
            })
            .collect();
        panel.append(&list);
        Side { panel, shield, names }
    }

    /// The current page, and how many are behind you (all, once installed)
    pub fn show(&self, at: usize, answered: usize) {
        repaint(&self.panel);
        for (i, (row, dot)) in self.names.iter().enumerate() {
            set_class(row, "vg-now", i == at);
            set_class(dot, "vg-answered", i < answered);
        }
        self.shield.set_lit(answered);
    }
}

/// Has the whole window painted anew, for a text that changed. Without a GPU (a
/// VM) GTK draws in software and repaints a row of pixels too few: specks of the
/// old text stayed, or the new one lacked its top. A background one step of blue
/// away leaves nothing out.
pub fn repaint(within: &impl IsA<gtk::Widget>) {
    thread_local!(static DUE: Cell<bool> = const { Cell::new(false) });
    let Some(win) = within.root() else { return };
    // with the next picture, and once for it: twice would undo it
    if !DUE.replace(true) {
        win.add_tick_callback(|win, _| {
            DUE.set(false);
            set_class(win, "vg-again", !win.has_css_class("vg-again"));
            glib::ControlFlow::Break
        });
    }
}

pub fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_follows_the_tighter_side_in_steps() {
        assert_eq!(scale_for(980, 640), 1.0);
        assert_eq!(scale_for(800, 600), 1.0);
        assert_eq!(scale_for(1920, 1080), 1.7);
        assert_eq!(scale_for(3840, 2160), 2.25);
    }
}
