//! veloguard-desktop-autostart <desktop> — start the VeloGuard session on a
//! desktop other than VeloGuard Hyprland (which starts its own, autostart.lua):
//! the same bar, quick panel, notifications, launcher, lock, wallpaper and
//! guard helpers, in the form each desktop takes them.
//!
//!   niri   — Waybar (niri layout), swaync, the quick panel, swayosd, Albert,
//!            hypridle/hyprlock, swaybg, clipboard history, polkit, VPN auto-protect
//!   cosmic — Waybar (COSMIC layout; COSMIC's own top panel steps aside), the
//!            quick panel, Albert, clipboard history
//!   i3     — polybar, dunst, the quick panel, Albert, picom, xss-lock + i3lock,
//!            feh, polkit, XDG autostart (dex)
//!   xfce   — the quick panel, Albert (the panel, notifications, lock, polkit
//!            and autostart are Xfce's own)
//!   gnome  — Albert (the rest is GNOME's own plus VeloGuard's Shell extension)
//!
//! Called by niri's spawn-at-startup / i3's exec, and through
//! /etc/xdg/autostart/veloguard-desktop.desktop on COSMIC, Xfce and GNOME.
//! Every component goes through veloguard-session-start (journal + retries).
use crate::{cmd, util};

const POLKIT: &str = "/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1";

fn start(argv: &[&str]) { cmd::detached(&[&["veloguard-session-start"], argv].concat()); }

fn running(name: &str) -> bool {
    // SAFETY: geteuid can't fail
    let uid = unsafe { libc::geteuid() }.to_string();
    cmd::ok(&["pgrep", "-u", &uid, "-x", name])
}

fn unless_running(name: &str, argv: &[&str]) {
    if !running(name) { start(argv); }
}

/// Software OpenGL: a VM without 3D, a GPU without its driver. picom's OpenGL
/// backend (Frost's blur) painted its first frame there and then nothing — the
/// i3 bar froze: the clock stopped, the guard and AI usage never appeared.
/// glxinfo says for sure; without it, a VM or no GPU render node counts.
fn software_gl() -> bool {
    if cmd::have("glxinfo") {
        let info = cmd::out(&["glxinfo", "-B"]).to_lowercase();
        return ["llvmpipe", "softpipe", "software rasterizer"].iter().any(|r| info.contains(r));
    }
    let mut nodes = std::fs::read_dir("/dev/dri").into_iter().flatten().flatten();
    !nodes.any(|n| n.file_name().to_string_lossy().starts_with("renderD")) || cmd::ok(&["systemd-detect-virt", "-q", "--vm"])
}

fn polkit_agent() {
    if util::which(POLKIT).is_some() && !running("polkit-gnome-au") { start(&[POLKIT]); }
}

fn clipboard_history() {
    for kind in ["text", "image"] { start(&["wl-paste", "--type", kind, "--watch", "cliphist", "store"]); }
}

fn waybar(layout: &str) {
    let config = format!("/usr/share/veloguard/desktop/waybar/{layout}.jsonc");
    unless_running("waybar", &["waybar", "-c", &config]);
}

fn niri() {
    waybar("niri");
    for program in ["swaync", "swayosd-server", "hypridle"] { unless_running(program, &[program]); }
    cmd::run(&["veloguard-session", "wallpaper"]);
    clipboard_history();
    polkit_agent();
    if cmd::have("fcitx5") && !running("fcitx5") { start(&["fcitx5", "-d", "--replace"]); }
    cmd::detached(&["veloguard-vpn-autoprotect"]);
}

fn i3() {
    cmd::run(&["veloguard-polybar"]);
    unless_running("dunst", &["dunst"]);
    // xrender on software OpenGL: the same translucency, no blur, never frozen
    let backend = if software_gl() { "xrender" } else { "glx" };
    unless_running("picom", &["picom", "--config", "/usr/share/veloguard/desktop/picom/picom.conf", "--backend", backend]);
    unless_running("xss-lock", &["xss-lock", "--transfer-sleep-lock", "--", "i3lock", "--nofork", "--color=0a0a12"]);
    cmd::run(&["veloguard-session", "wallpaper"]);
    polkit_agent();
    // XDG autostart: VPN auto-protect, the input method, …
    if cmd::have("dex") { cmd::ok(&["dex", "--autostart", "--environment", "i3"]); }
}

pub fn main(args: &[String]) -> i32 {
    let de = match args.first().filter(|a| !a.is_empty()) {
        Some(de) => de.clone(),
        None => cmd::out(&["veloguard-session", "de"]),
    };
    // The theme (and its colour files for rofi/polybar/dunst/i3/niri) first:
    // everything below reads them.
    cmd::ok(&["veloguard-theme", "ensure"]);
    // Once per account and desktop: the settings that make it look like VeloGuard.
    cmd::ok(&["veloguard-desktop-setup", "--session", &de]);
    // The session's environment to systemd / D-Bus (portals, app launches).
    cmd::ok(&["systemctl", "--user", "import-environment", "DISPLAY", "WAYLAND_DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE",
              "NIRI_SOCKET", "I3SOCK"]);
    cmd::ok(&["dbus-update-activation-environment", "--systemd", "DISPLAY", "WAYLAND_DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE"]);
    match de.as_str() {
        "niri" => niri(),
        "cosmic" => {
            waybar("cosmic");
            clipboard_history();
        }
        "i3" => i3(),
        _ => {}
    }
    // The quick panel (not on GNOME: its own quick settings carry the same
    // toggles) and the search bar, everywhere.
    if de != "gnome" && cmd::have("qs") && !cmd::ok(&["qs", "-c", "veloguard", "ipc", "call", "panel", "close"]) {
        start(&["qs", "-c", "veloguard", "-n"]);
    }
    if cmd::have("albert") { unless_running("albert", &["albert"]); }
    // "Hey Guard": the voice listener, if this person turned it on and the engines
    // are installed (the unit's own conditions). Its pop-up lives in the quick
    // panel's shell (GNOME: in the VeloGuard extension).
    cmd::ok(&["systemctl", "--user", "start", "veloguard-voice.service"]);
    // First boot: the guard's AI-plane setup wizard (once).
    cmd::detached(&["veloguard-firstboot-desktop"]);
    0
}
