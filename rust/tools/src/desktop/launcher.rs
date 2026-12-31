//! veloguard-albert — an application menu in Albert's place, where there's no Albert:
//! on ARM (our package is an x86_64 build) and while Clean Config can't build it. It's
//! linked as `albert`, so the desktops' keys and buttons stay as they're written:
//!
//!   albert toggle | show   the application menu; pressed again, it closes
//!   albert hide            closes it
//!   albert                 nothing (the daemon a session starts)
//!
//! fuzzel if it's there (Clean Config brings it), else what our own menus open on this
//! desktop: wofi, or rofi on X11. GNOME has neither: its overview is on the Super key.
use super::dmenu;
use crate::cmd;

const MENUS: [&str; 3] = ["fuzzel", "wofi", "rofi"];

pub fn main(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("hide") => { close(); }
        Some("toggle" | "show") if !close() => return open(),
        _ => {}
    }
    0
}

/// Was one open?
fn close() -> bool { MENUS.into_iter().filter(|m| cmd::ok(&["pkill", "-x", m])).count() > 0 }

fn open() -> i32 {
    if cmd::env("WAYLAND_DISPLAY").is_some() && cmd::have("fuzzel") { return cmd::exec(&["fuzzel"]); }
    match dmenu::backend().as_deref() {
        Some("wofi") => cmd::exec(&["wofi", "--show", "drun"]),
        Some("rofi") => cmd::exec(&["rofi", "-show", "drun"]),
        _ => 1,
    }
}
