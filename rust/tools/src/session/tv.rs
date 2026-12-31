//! VeloGuard TV, the home-theater session: its start, the remote's Home key and
//! its "Desktop" tile.
//!
//! veloguard-tv-session: Hyprland with VeloGuard TV's own config
//! (desktop/defaults/tv/hyprland.lua): the launcher full screen, apps full screen
//! over it, a remote's keys (HDMI-CEC through veloguard-cec-keys; IR and
//! Bluetooth remotes are keyboards already). The desktop instead when the disc's
//! boot menu was asked to install.
//!
//! veloguard-tv-home: close the app on screen, never the launcher underneath
//! (Quickshell's window), so the launcher shows again.
//!
//! veloguard-tv-desktop: the next login is the VeloGuard Hyprland desktop, and
//! this session ends so the automatic login takes you there (its "Return to TV"
//! brings the TV back).
use crate::cmd;

pub fn session(_: &[String]) -> i32 {
    if super::install_asked() {
        cmd::exec(&["start-hyprland"]);
        return cmd::exec(&["Hyprland"]);
    }
    cmd::exec(&["Hyprland", "--config", "/usr/share/veloguard/desktop/tv/hyprland.lua"])
}

fn close_window() -> i32 { super::silent(&["hyprctl", "dispatch", "hl.dsp.window.close()"]) }

pub fn home(_: &[String]) -> i32 {
    let window: serde_json::Value = serde_json::from_str(&cmd::out(&["hyprctl", "activewindow", "-j"])).unwrap_or_default();
    match window["class"].as_str().unwrap_or("") {
        "" | "org.quickshell" | "quickshell" => 0,
        _ => close_window(),
    }
}

pub fn desktop(_: &[String]) -> i32 {
    if cmd::run(&["pkexec", "/usr/local/bin/veloguard-session-switch", "hyprland"]) != 0 {
        cmd::run(&["notify-send", "VeloGuard TV", "Couldn't switch to the desktop"]);
        return 1;
    }
    super::silent(&["hyprctl", "dispatch", "hl.dsp.exit()"])
}
