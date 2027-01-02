//! What a desktop's bar, menus and keys call, and what starts the installers
//! from the live disc.
use std::ffi::{CString, OsStr, OsString};
use std::process::{Command, Stdio};

use crate::{Tool, cmd, files};

mod bt_menu;
mod bt_pair;
mod dmenu;
mod guard_menu;
mod hypr;
mod install;
mod install_gui;
mod launcher;
mod notify;
mod osd;
mod polybar;
mod powermenu;
mod quickpanel;
pub mod sound;
mod tor_browser;
mod waybar_guard;
mod wifi_menu;
mod workspace;

pub const TOOLS: &[Tool] = &[
    Tool { name: "veloguard-albert", links: &[], what: "an application menu in Albert's place, where there is none", run: launcher::main },
    Tool { name: "veloguard-bt-menu", links: &["/usr/local/bin/veloguard-bt-menu"], what: "the bar's Bluetooth button: the panel's page, or a list; pairs for the page", run: bt_menu::main },
    Tool { name: "veloguard-close-workspace", links: &["/usr/local/bin/veloguard-close-workspace"], what: "close every window on this workspace",
           run: workspace::close },
    Tool { name: "veloguard-dmenu", links: &["/usr/local/bin/veloguard-dmenu"], what: "one menu for every desktop: wofi, rofi or zenity", run: dmenu::main },
    Tool { name: "veloguard-guard-menu", links: &["/usr/local/bin/veloguard-guard-menu"], what: "the guard's menu: VPN, network trust, AI agent",
           run: guard_menu::main },
    Tool { name: "veloguard-hypr", links: &["/usr/local/bin/veloguard-hypr"], what: "the Hyprland dispatches every release accepts: dpms, exit",
           run: hypr::main },
    Tool { name: "veloguard-install", links: &["/usr/local/bin/veloguard-install"], what: "install any kind of install file, or a URL to one",
           run: install::main },
    Tool { name: "veloguard-install-gui", links: &["/usr/local/bin/veloguard-install-gui"], what: "start Calamares from the live session",
           run: install_gui::main },
    Tool { name: "veloguard-notify", links: &["/usr/local/bin/veloguard-notify"], what: "a notification that can be handed to an AI agent",
           run: notify::main },
    Tool { name: "veloguard-osd", links: &["/usr/local/bin/veloguard-osd"], what: "the media keys: volume, microphone, brightness", run: osd::main },
    Tool { name: "veloguard-polybar", links: &["/usr/local/bin/veloguard-polybar"], what: "(re)start the top bar on i3", run: polybar::main },
    Tool { name: "veloguard-powermenu", links: &["/usr/local/bin/veloguard-powermenu"], what: "the power menu on every desktop", run: powermenu::main },
    Tool { name: "veloguard-quickpanel", links: &["/usr/local/bin/veloguard-quickpanel"], what: "the top bar's quick panel", run: quickpanel::main },
    Tool { name: "veloguard-sound", links: &["/usr/local/bin/veloguard-sound"], what: "where the sound plays: the device connected last, or the one you pick",
           run: sound::main },
    Tool { name: "veloguard-switch-layout", links: &["/usr/local/bin/veloguard-switch-layout"], what: "the next keyboard layout",
           run: workspace::switch_layout },
    Tool { name: "veloguard-tor-browser", links: &[], what: "the Tor Project's browser on ARM, where Arch's launcher has none", run: tor_browser::main },
    Tool { name: "veloguard-waybar-guard", links: &["/usr/local/bin/veloguard-waybar-guard"], what: "the guard's state as one line of JSON for the bar",
           run: waybar_guard::main },
    Tool { name: "veloguard-wifi-menu", links: &["/usr/local/bin/veloguard-wifi-menu"], what: "the bar's Wi-Fi button: the panel's page, or a list",
           run: wifi_menu::main },
];

/// `[ -r path ]`.
fn readable(path: &str) -> bool {
    // SAFETY: access only reads the NUL-terminated path
    CString::new(path).is_ok_and(|p| unsafe { libc::access(p.as_ptr(), libc::R_OK) } == 0)
}

/// Is this line in the file? (the trusted-networks list)
fn listed(path: &str, line: &str) -> bool { readable(path) && files::read(path).lines().any(|l| l == line) }

/// The staged kernel update's version ("" when the file names none); None when nothing is staged.
fn staged_version(pending: &str) -> Option<String> { readable(pending).then(|| files::read(pending).lines().find_map(version).unwrap_or_default()) }

/// The last `"version": "…"` of a line.
fn version(line: &str) -> Option<String> {
    let blank = |s: &str| s.trim_start_matches(|c: char| c.is_ascii_whitespace()).to_string();
    let value = |after: &str| {
        let rest = blank(&blank(after).strip_prefix(':')?.to_string()).strip_prefix('"')?.to_string();
        rest.split_once('"').map(|(v, _)| v.to_string())
    };
    line.rmatch_indices("\"version\"").find_map(|(at, key)| value(&line[at + key.len()..]))
}

/// `argv…` with `>/dev/null`, `2>/dev/null` or both; its exit code.
fn redirected<S: AsRef<OsStr>>(argv: &[S], out: bool, err: bool) -> i32 {
    let mut c = Command::new(argv[0].as_ref());
    c.args(&argv[1..]);
    if out { c.stdout(Stdio::null()); }
    if err { c.stderr(Stdio::null()); }
    match c.status() {
        Ok(s) => s.code().unwrap_or_else(|| 128 + std::os::unix::process::ExitStatusExt::signal(&s).unwrap_or(0)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if !err { eprintln!("{}: command not found", argv[0].as_ref().to_string_lossy()); }
            127
        }
        Err(_) => 126,
    }
}

/// Our arguments as they came, odd bytes and all (`args` are the same ones as text).
fn raw(args: &[String]) -> Vec<OsString> {
    let all: Vec<OsString> = std::env::args_os().collect();
    all[all.len().saturating_sub(args.len())..].to_vec()
}

/// A quiet note from one of the bar's menus.
fn note(title: &str, text: &str) { cmd::notify(title, text); }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_staged_version_is_read_from_the_marker() {
        assert_eq!(version(r#"{"version": "6.18.2-1", "x": 1}"#).as_deref(), Some("6.18.2-1"));
        assert_eq!(version(r#"  "version" :"a", "version":"b""#).as_deref(), Some("b"));
        assert_eq!(version(r#"{"version": 3}"#), None);
        assert_eq!(staged_version("/nonexistent"), None);
    }
}
