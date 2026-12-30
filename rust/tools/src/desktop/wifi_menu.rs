//! veloguard-wifi-menu — Wi-Fi from the bar: networks around you (signal,
//! security, which one you're on, whether VeloGuard trusts it), connect —
//! asking for the password if it's new —, Wi-Fi on/off, the full settings.
use std::collections::HashSet;
use std::process::{Command, Stdio};

use crate::{cmd, files, util};

const TRUSTED: &str = "/var/lib/veloguard/trusted-ssids";
const TRUSTED_MARK: &str = "  🛡 trusted";
const OPEN: char = '\u{f099e}';

fn menu(prompt: &str, rows: &[String]) -> Option<String> { cmd::menu(prompt, rows, 460, 420) }

fn note(text: &str) { super::note("Wi-Fi", text); }

fn settings() -> i32 { cmd::exec(&["alacritty", "-e", "nmtui"]) }

pub fn main(_: &[String]) -> i32 {
    if cmd::out(&["nmcli", "-t", "radio", "wifi"]) != "enabled" { return turn_on(); }
    // a fresh scan for next time: not waited for
    let _ = Command::new("nmcli").args(["-t", "device", "wifi", "rescan"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    // (-e no: no escapes — the name comes last, so it may hold any character)
    let list = cmd::out(&["nmcli", "-t", "-e", "no", "-f", "IN-USE,SIGNAL,SECURITY,SSID", "device", "wifi", "list"]);
    let mut entries = rows(&list, &files::read(TRUSTED));
    if entries.is_empty() { entries.push(String::new()); }
    entries.extend(["\u{f05aa}  Turn Wi-Fi off", "  Network settings…"].map(String::from));
    let Some(choice) = menu("Wi-Fi networks", &entries) else { return 0 };
    if choice.ends_with("Turn Wi-Fi off") {
        if cmd::run(&["nmcli", "radio", "wifi", "off"]) == 0 { note("Wi-Fi off"); }
        return 0;
    }
    if choice.ends_with("Network settings…") { return settings(); }
    let ssid = name(&choice);
    if ssid.is_empty() { return 0; }
    connect(ssid, choice.contains(OPEN));
    0
}

fn turn_on() -> i32 {
    let rows = ["Turn Wi-Fi on", "Network settings…"].map(String::from);
    match menu("Wi-Fi is off", &rows).as_deref() {
        Some("Turn Wi-Fi on") => {
            if cmd::run(&["nmcli", "radio", "wifi", "on"]) == 0 { note("Wi-Fi on"); }
            0
        }
        Some("Network settings…") => settings(),
        _ => 0,
    }
}

/// A row per network, strongest first as nmcli lists them; each name once.
fn rows(list: &str, trusted: &str) -> Vec<String> {
    let trusted: HashSet<&str> = trusted.lines().collect();
    let mut seen = HashSet::new();
    list.lines().filter_map(|line| {
        let mut f = line.splitn(4, ':');
        let (in_use, signal, security, ssid) = (f.next()?, f.next()?, f.next()?, f.next()?);
        if !signal.bytes().all(|b| b.is_ascii_digit()) || ssid.is_empty() || !seen.insert(ssid) { return None; }
        let signal: u64 = signal.parse().unwrap_or(0);
        let bars = if signal > 75 { "\u{f0928}" } else if signal > 50 { "\u{f0925}" } else if signal > 25 { "\u{f0922}" } else { "\u{f091f}" };
        let lock = if security.is_empty() || security == "--" { OPEN.to_string() } else { String::new() };
        let mark = if in_use == "*" { "● " } else { "  " };
        let known = if trusted.contains(ssid) { TRUSTED_MARK } else { "" };
        Some(format!("{mark}{bars} {lock}  {ssid}{known}"))
    }).collect()
}

/// The network's name out of its row (anything else is taken as typed).
fn name(row: &str) -> &str {
    let strip = || {
        let rest = row.strip_prefix("● ").or_else(|| row.strip_prefix("  "))?;
        let (bars, rest) = rest.split_once(' ')?;
        let (_lock, rest) = rest.split_once(' ')?;
        rest.strip_prefix(' ').filter(|_| !bars.is_empty())
    };
    let name = strip().unwrap_or(row);
    name.strip_suffix(TRUSTED_MARK).unwrap_or(name)
}

/// A connection NetworkManager already keeps under this name?
fn saved(ssid: &str) -> bool {
    let (rc, names) = cmd::get(&["nmcli", "-t", "-f", "NAME", "connection", "show"]);
    rc == 0 && names.lines().any(|n| util::unescape(n) == ssid)
}

fn connect(ssid: &str, open: bool) {
    if saved(ssid) {
        let up = cmd::ok(&["nmcli", "connection", "up", "id", ssid]);
        return note(&format!("{} {ssid}", if up { "Connected to" } else { "Couldn't connect to" }));
    }
    let mut password = String::new();
    if !open {
        let (rc, typed) = cmd::feed(&["veloguard-dmenu", "--password", "-p", &format!("Password for {ssid}"), "--width", "420"], b"");
        if rc != 0 { return; }
        password = typed;
    }
    // (nmcli takes a new network's password only as an argument)
    let mut argv = vec!["nmcli", "device", "wifi", "connect", ssid];
    if !password.is_empty() { argv.extend(["password", &password]); }
    let out = cmd::both(&argv).1;
    if out.contains("successfully") { return note(&format!("Connected to {ssid}")); }
    let why = out.rsplit_once(": ").map_or(out.as_str(), |(_, why)| why);
    note(&format!("Couldn't connect to {ssid}: {why}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_survives_the_menu() {
        let list = "*:80:WPA2:Home: the\\best\n:60::Cafe  Guest\n:10:--:x\n:5:WPA2:x\n:5:WPA2:\n";
        let r = rows(list, "Cafe  Guest\n");
        assert_eq!(r, ["● \u{f0928}   Home: the\\best", "  \u{f0925} \u{f099e}  Cafe  Guest  🛡 trusted", "  \u{f091f} \u{f099e}  x"]);
        assert_eq!(r.iter().map(|r| name(r)).collect::<Vec<_>>(), ["Home: the\\best", "Cafe  Guest", "x"]);
        assert_eq!((name("typed in"), name("  two words"), name("")), ("typed in", "  two words", ""));
    }
}
