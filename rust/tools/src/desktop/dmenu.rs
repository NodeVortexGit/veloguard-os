//! veloguard-dmenu — one menu for every desktop VeloGuardOS offers. Reads the
//! choices on stdin (one per line), prints the one picked; exit 1 if cancelled,
//! like dmenu. Every VeloGuard menu (guard, VPN, Wi-Fi, Bluetooth, power,
//! theme, agents) goes through here, so the same buttons work everywhere:
//!
//!   Hyprland, niri, COSMIC (Wayland + layer-shell) → wofi
//!   i3, Xfce (X11)                                   → rofi
//!   GNOME (Mutter has no layer-shell: wofi can't open) → zenity
//!
//!   veloguard-dmenu [-p PROMPT] [--password] [--width W] [--height H]
//!
//! VELOGUARD_DMENU=wofi|rofi|zenity forces a backend. A missing tool falls
//! back to the next one that exists.
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use crate::cmd;

#[derive(Debug, PartialEq)]
struct Menu { prompt: String, password: bool, width: String, height: String }

/// The options; Err with the one we don't know.
fn options(args: &[String]) -> Result<Menu, &str> {
    let mut m = Menu { prompt: String::new(), password: false, width: "380".into(), height: "320".into() };
    let mut args = args.iter();
    while let Some(option) = args.next() {
        let mut value = || args.next().cloned().unwrap_or_default();
        match option.as_str() {
            "-p" | "--prompt" => m.prompt = value(),
            "--password" => m.password = true,
            "--width" => m.width = value(),
            "--height" => m.height = value(),
            "-i" | "--insensitive" => {} // always case-insensitive
            other => return Err(other),
        }
    }
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !number(&m.width) { m.width = "380".into(); }
    if !number(&m.height) { m.height = "320".into(); }
    Ok(m)
}

/// The menu program for this desktop, if it has one.
pub fn backend() -> Option<String> {
    let wayland = cmd::env("WAYLAND_DISPLAY").is_some();
    let x11 = cmd::env("DISPLAY").is_some();
    let want = cmd::env("VELOGUARD_DMENU").unwrap_or_else(|| {
        let desktop = cmd::env_or("XDG_CURRENT_DESKTOP", "");
        let gnome = desktop.contains("GNOME") || desktop.contains("gnome");
        if gnome { "zenity" } else if wayland { "wofi" } else if x11 { "rofi" } else { "zenity" }.into()
    });
    let usable = |b: &str| match b {
        "wofi" => wayland && cmd::have("wofi"),
        "rofi" => (x11 || wayland) && cmd::have("rofi"),
        "zenity" => cmd::have("zenity"),
        _ => false,
    };
    [want.as_str(), "zenity", "wofi", "rofi"].into_iter().find(|b| usable(b)).map(String::from)
}

pub fn main(args: &[String]) -> i32 {
    let m = match options(args) {
        Ok(m) => m,
        Err(unknown) => {
            eprintln!("veloguard-dmenu: unknown option {unknown}");
            return 2;
        }
    };
    let Some(backend) = backend() else {
        eprintln!("veloguard-dmenu: no menu program (wofi, rofi or zenity)");
        return 1;
    };
    let mut c = Command::new(&backend);
    let title = if m.prompt.is_empty() { "VeloGuard" } else { &m.prompt };
    // The password prompt has no list: stdin is ignored.
    match (backend.as_str(), m.password) {
        ("wofi", true) => c.args(["--dmenu", "--password", "--width", &m.width, "--height", "80", "-p", &m.prompt]).stdin(Stdio::null()),
        ("rofi", true) => c.args(["-dmenu", "-password", "-l", "0", "-p", &m.prompt]).stdin(Stdio::null()),
        (_, true) => c.arg("--password").arg(format!("--title={title}")).stderr(Stdio::null()),
        ("wofi", _) => c.args(["--dmenu", "--insensitive", "--width", &m.width, "--height", &m.height, "-p", &m.prompt]),
        // -i: case-insensitive; the theme comes from ~/.config/rofi/config.rasi
        // (the active VeloGuard theme's colours, written by veloguard-theme).
        ("rofi", _) => c.args(["-dmenu", "-i", "-p", title, "-theme-str"]).arg(format!("window {{ width: {}px; }}", m.width)),
        // One column, no header: a plain list. zenity reads the rows from stdin.
        _ => {
            let height = (m.height.parse::<u64>().unwrap_or(320).saturating_add(80)).to_string();
            c.args(["--list", &format!("--title={title}"), &format!("--text={title}"), &format!("--column={}", m.prompt),
                    "--hide-header", "--width", &m.width, "--height", &height]).stderr(Stdio::null())
        }
    };
    let e = c.exec();
    eprintln!("veloguard-dmenu: {backend}: {e}");
    126
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_have_defaults() {
        let of = |a: &[&str]| {
            let a: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            options(&a).map(|m| [m.prompt, m.width, m.height]).map_err(String::from)
        };
        assert_eq!(of(&[]).unwrap(), ["", "380", "320"]);
        assert_eq!(of(&["-p", "a b", "--width", "x", "-i", "--height", "9"]).unwrap(), ["a b", "380", "9"]);
        assert_eq!(of(&["--prompt"]).unwrap(), ["", "380", "320"]);
        assert!(options(&["--nope".to_string()]).is_err());
    }
}
