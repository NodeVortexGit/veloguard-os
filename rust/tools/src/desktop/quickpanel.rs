//! veloguard-quickpanel [--usage] — the top bar's quick panel (Quickshell,
//! /etc/xdg/quickshell/veloguard): toggles, sliders, media, AI plan usage.
//! Super alone and the bar's 󰒓 open it; --usage (the bar's AI-usage button)
//! opens it scrolled to the usage bars. Notifications are separate: the bell
//! and Super+N.
//!
//! Hyprland, niri and COSMIC show it as a layer over the screen; i3 and Xfce as
//! an X11 panel window. GNOME has its own quick settings, which VeloGuard's
//! GNOME Shell extension fills with the same toggles (and the AI usage).
use crate::cmd;

pub fn main(args: &[String]) -> i32 {
    let usage = args.first().is_some_and(|a| a == "--usage");
    if cmd::out(&["veloguard-session", "de"]) == "gnome" {
        let method = format!("io.veloguard.Shell.{}", if usage { "ShowUsage" } else { "ShowQuickSettings" });
        if cmd::ok(&["gdbus", "call", "--session", "--dest", "org.gnome.Shell", "--object-path", "/io/veloguard/Shell", "--method", &method]) {
            return 0;
        }
        return cmd::exec(&["veloguard-guard-menu"]);
    }
    let call = ["qs", "-c", "veloguard", "ipc", "call", "panel", if usage { "usage" } else { "toggle" }];
    if cmd::ok(&call) { return 0; }
    // not running yet (the first seconds of a session, or it crashed): start it
    cmd::detached(&["qs", "-c", "veloguard", "-n"]);
    for _ in 0..10 {
        cmd::sleep(0.3);
        if cmd::ok(&call) { return 0; }
    }
    cmd::exec(&["veloguard-guard-menu"]) // Quickshell missing: the guard menu at least
}
