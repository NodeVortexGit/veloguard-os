//! veloguard-polybar — (re)start the VeloGuard top bar on i3: one polybar per
//! monitor, with this machine's battery / AC adapter filled in and the modules
//! it has no hardware for left out (no battery on a desktop PC, no Wi-Fi on a
//! wired box). Config: ~/.config/polybar/config.ini (VeloGuard's, yours to
//! edit), else the shipped one.
use std::path::{Path, PathBuf};

use crate::{cmd, files, util};

#[derive(Default)]
struct Hardware { battery: Option<String>, adapter: Option<String>, wifi: bool, wired: bool }

/// What /sys/class says there is, in name order (the first battery and adapter count).
fn hardware(class: &Path) -> Hardware {
    let entries = |dir: &str| -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = std::fs::read_dir(class.join(dir)).into_iter().flatten().filter_map(|e| Some(e.ok()?.path())).collect();
        all.sort();
        all.retain(|p| !name(p).starts_with('.'));
        all
    };
    let mut h = Hardware::default();
    let line = |path: PathBuf| files::read(path).trim_end_matches('\n').to_string();
    for d in entries("power_supply") {
        match line(d.join("type")).as_str() {
            "Battery" if line(d.join("scope")) != "Device" => { h.battery.get_or_insert_with(|| name(&d)); }
            "Mains" => { h.adapter.get_or_insert_with(|| name(&d)); }
            _ => {}
        }
    }
    for d in entries("net").into_iter().filter(|d| name(d) != "lo") {
        if d.join("wireless").is_dir() || d.join("phy80211").is_dir() {
            h.wifi = true;
        } else if d.join("device").exists() {
            h.wired = true;
        }
    }
    h
}

fn name(path: &Path) -> String { path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }

fn modules(h: &Hardware) -> String {
    let mut mods = vec!["ai-usage", "guard", "xkeyboard"];
    if h.wifi || !h.wired { mods.push("wifi"); }
    if h.wired { mods.push("wired"); }
    mods.extend(["bluetooth", "pulseaudio", "backlight", "power-profile"]);
    if h.battery.is_some() { mods.push("battery"); }
    mods.extend(["tray", "notifications", "quickpanel"]);
    mods.join(" ")
}

pub fn main(_: &[String]) -> i32 {
    let mut config = format!("{}/.config/polybar/config.ini", util::home().display());
    if !super::readable(&config) { config = "/usr/share/veloguard/desktop/polybar/config.ini".into(); }
    // SAFETY: geteuid can't fail and touches nothing
    let me = unsafe { libc::geteuid() }.to_string();
    cmd::run(&["pkill", "-u", &me, "-x", "polybar"]);
    while cmd::ok(&["pgrep", "-u", &me, "-x", "polybar"]) { cmd::sleep(0.2); }

    let h = hardware(Path::new("/sys/class"));
    let mods = modules(&h);
    let set = |name: &str, value: &str| {
        // SAFETY: we have a single thread
        unsafe { std::env::set_var(name, value) }
    };
    set("VG_MODULES", &mods);
    set("VG_BAT", h.battery.as_deref().unwrap_or("BAT0"));
    set("VG_ADP", h.adapter.as_deref().unwrap_or("AC"));
    let listed = cmd::out(&["polybar", "--list-monitors"]);
    let monitors = listed.split('\n').map(|l| l.split(':').next().unwrap_or(""));
    for (i, monitor) in monitors.enumerate() {
        // the tray only on the first bar (one tray per X screen)
        set("VG_MODULES", &if i > 0 { mods.replacen(" tray", "", 1) } else { mods.clone() });
        set("MONITOR", monitor);
        cmd::detached(&["veloguard-session-start", "polybar", "-c", &config, "veloguard"]);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_shows_what_the_machine_has() {
        let d = files::Temp::folder("vg-sys-").unwrap();
        let put = |at: &str, text: &str| {
            let at = d.path().join(at);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        };
        let none = hardware(d.path());
        assert_eq!(modules(&none), "ai-usage guard xkeyboard wifi bluetooth pulseaudio backlight power-profile tray notifications quickpanel");
        put("power_supply/AC0/type", "Mains\n");
        put("power_supply/BAT1/type", "Battery\n");
        put("power_supply/BAT2/type", "Battery\n");
        put("power_supply/AAmouse/type", "Battery\n");
        put("power_supply/AAmouse/scope", "Device\n");
        put("net/lo/device", "");
        put("net/enp3s0/device", "");
        let h = hardware(d.path());
        assert_eq!((h.battery.as_deref(), h.adapter.as_deref(), h.wifi, h.wired), (Some("BAT1"), Some("AC0"), false, true));
        assert_eq!(modules(&h), "ai-usage guard xkeyboard wired bluetooth pulseaudio backlight power-profile battery tray notifications quickpanel");
        put("net/wlan0/wireless/x", "");
        assert!(modules(&hardware(d.path())).starts_with("ai-usage guard xkeyboard wifi wired "));
    }
}
