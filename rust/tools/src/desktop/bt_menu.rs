//! veloguard-bt-menu — the bar's Bluetooth button: opens the quick panel's live
//! Bluetooth page. Where the shell can't show it: a list to switch on/off and to
//! connect your paired devices (battery when the device reports it).
//! `pair PATH` and `connect PATH` are the page's helper (bt_pair.rs).
use std::time::Duration;

use super::{bt_pair, quickpanel};
use crate::{cmd, util};

const PAIR: &str = "\u{f00b0}  Pair a new device…";
const OFF: &str = "\u{f00b2}  Turn Bluetooth off";
const SETTINGS: &str = "  Bluetooth settings…";

fn menu(prompt: &str, rows: &[String]) -> Option<String> { cmd::menu(prompt, rows, 440, 380) }

fn note(text: &str) { super::note("Bluetooth", text); }

/// `bluetoothctl … >/dev/null`, errors shown.
fn control(args: &[&str]) -> i32 { super::redirected(&[&["bluetoothctl"], args].concat(), true, false) }

pub fn main(args: &[String]) -> i32 {
    if args.first().is_some_and(|a| a == "pair" || a == "connect") { return bt_pair::main(args); }
    if !util::has_bluetooth() {
        note("This computer has no Bluetooth adapter");
        return 0;
    }
    if quickpanel::page("bluetooth") { return 0; }
    let state = util::run_for(&["bluetoothctl", "show"], Duration::from_secs(5));
    if !state.contains("Powered: yes") { return turn_on(); }
    let mut rows: Vec<String> = paired().lines().filter_map(device).map(|(mac, name)| row(mac, name)).collect();
    rows.extend([PAIR, OFF, SETTINGS].map(String::from));
    let Some(choice) = menu("Bluetooth", &rows) else { return 0 };
    if choice.ends_with("Turn Bluetooth off") {
        if control(&["power", "off"]) == 0 { note("Bluetooth off"); }
        return 0;
    }
    if choice.ends_with("Bluetooth settings…") || choice.ends_with("Pair a new device…") { return cmd::exec(&["blueman-manager"]); }
    let Some(mac) = chosen(&choice) else { return 0 };
    if choice.starts_with("● ") {
        let rc = control(&["disconnect", mac]);
        if rc == 0 { note("Disconnected"); }
        return rc;
    }
    let connected = cmd::ok(&["bluetoothctl", "connect", mac]);
    note(if connected { "Connected" } else { "Couldn't connect — is the device on and nearby?" });
    0
}

fn turn_on() -> i32 {
    let rows = ["Turn Bluetooth on", "Bluetooth settings…"].map(String::from);
    match menu("Bluetooth is off", &rows).as_deref() {
        Some("Turn Bluetooth on") => {
            cmd::get(&["rfkill", "unblock", "bluetooth"]);
            if control(&["power", "on"]) == 0 { note("Bluetooth on"); }
            0
        }
        Some("Bluetooth settings…") => cmd::exec(&["blueman-manager"]),
        _ => 0,
    }
}

/// The paired devices, as newer or older bluetoothctl lists them.
fn paired() -> String {
    let (rc, mut list) = cmd::get(&["bluetoothctl", "devices", "Paired"]);
    if rc != 0 {
        list = [list, cmd::out(&["bluetoothctl", "paired-devices"])].join("\n");
    }
    list
}

/// "Device MAC the name" → (MAC, name).
fn device(line: &str) -> Option<(&str, &str)> {
    let blank = |c: char| c == ' ' || c == '\t';
    let (_, rest) = line.trim_matches(blank).split_once(blank)?;
    let rest = rest.trim_start_matches(blank);
    let (mac, name) = rest.split_once(blank).unwrap_or((rest, ""));
    (!mac.is_empty()).then(|| (mac, name.trim_start_matches(blank)))
}

fn row(mac: &str, name: &str) -> String {
    let info = cmd::out(&["bluetoothctl", "info", mac]);
    let on = if info.contains("Connected: yes") { "● " } else { "  " };
    let battery = info.lines().find_map(battery).map(|b| format!(" · {b}%")).unwrap_or_default();
    format!("{on}{name}{battery}  [{mac}]")
}

/// "Battery Percentage: 0x64 (100)" → "100".
fn battery(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once("Battery Percentage: ")?;
    rest.rmatch_indices('(').find_map(|(at, _)| {
        let after = &rest[at + 1..];
        let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        after[digits..].starts_with(')').then(|| &after[..digits])
    })
}

/// The MAC in brackets at the row's end.
fn chosen(row: &str) -> Option<&str> {
    let inside = row.strip_suffix(']')?;
    let at = inside.len().checked_sub(18)?;
    let mac = inside.get(at..)?.strip_prefix('[')?;
    mac.bytes().all(|b| b.is_ascii_hexdigit() || b == b':').then_some(mac)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_are_read_and_picked() {
        assert_eq!(device("Device AA:BB:CC:DD:EE:FF  My  Buds "), Some(("AA:BB:CC:DD:EE:FF", "My  Buds")));
        assert_eq!(device("Device"), None);
        assert_eq!(battery("\tBattery Percentage: 0x64 (100)"), Some("100"));
        assert_eq!(battery("\tName: x"), None);
        assert_eq!(chosen("● Buds · 5%  [AA:BB:CC:DD:EE:FF]"), Some("AA:BB:CC:DD:EE:FF"));
        assert_eq!((chosen("Buds [x]"), chosen("ü]"), chosen(SETTINGS)), (None, None, None));
    }
}
