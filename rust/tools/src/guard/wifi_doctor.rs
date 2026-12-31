//! veloguard-wifi-doctor — one-shot Wi-Fi diagnosis (+ optional safe fixes).
//!
//!   veloguard-wifi-doctor              # read-only: collect evidence + diagnose
//!   sudo veloguard-wifi-doctor --fix   # also apply the standard remediations
//!
//! Always writes the full evidence to ~/veloguard-wifi-report.txt (root:
//! /var/log/veloguard-wifi-report.txt): attach that file when asking for help.
//! Checks are generic; the hints are tuned to the hardware we ship on (Realtek rtw88).
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use super::{merged, wifi_autodetect::names};
use crate::{cmd, files};

const SYS: &str = "/sys";

struct Report { path: String, issues: Vec<String> }

impl Report {
    /// To the file alone.
    fn keep(&self, bytes: &[u8]) { let _ = std::fs::OpenOptions::new().append(true).create(true).open(&self.path).and_then(|mut f| f.write_all(bytes)); }

    /// `tee -a`: the screen and the file.
    fn tee(&self, bytes: &[u8]) {
        let _ = std::io::stdout().write_all(bytes).and_then(|()| std::io::stdout().flush());
        self.keep(bytes);
    }

    fn log(&self, line: &str) { self.tee(format!("{line}\n").as_bytes()); }

    fn section(&self, title: &str) { self.tee(format!("\n===== {title} =====\n").as_bytes()); }

    /// A command's output, errors and all.
    fn show(&self, argv: &[&str]) { self.tee(&merged(argv).1); }

    fn issue(&mut self, text: impl Into<String>) { self.issues.push(text.into()); }
}

fn first_line(text: String) -> String { text.split('\n').next().unwrap_or("").to_string() }

fn last(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    lines[lines.len().saturating_sub(n)..].concat()
}

/// The USB devices Realtek made.
fn realtek() -> Vec<String> {
    let all = format!("{SYS}/bus/usb/devices");
    names(&all).into_iter().map(|n| format!("{all}/{n}")).filter(|d| files::read(format!("{d}/idVendor")).trim_end_matches('\n') == "0bda").collect()
}

fn radios(r: &mut Report) {
    r.section("rfkill");
    r.show(&["rfkill", "list"]);
    for (what, issue) in [("Soft blocked: yes", "a radio is soft-blocked"), ("Hard blocked: yes", "a radio is HARD-blocked — flip the laptop's airplane-mode key (Fn+radio)")] {
        let (rc, out) = cmd::get(&["rfkill", "list"]);
        if rc == 0 && out.contains(what) { r.issue(issue); }
    }
    r.section("NetworkManager state");
    r.show(&["nmcli", "general", "status"]);
    r.show(&["nmcli", "device"]);
}

fn hardware(r: &mut Report) {
    r.section("wifi interfaces + drivers");
    let net = format!("{SYS}/class/net");
    let wifi: Vec<String> = names(&net).into_iter().filter(|n| Path::new(&format!("{net}/{n}/phy80211")).exists() || Path::new(&format!("{net}/{n}/wireless")).is_dir()).collect();
    for name in &wifi {
        let driver = std::fs::canonicalize(format!("{net}/{name}/device/driver")).ok();
        let driver = driver.as_ref().and_then(|p| p.file_name()).map_or("?".into(), |f| f.to_string_lossy().into_owned());
        r.log(&format!("  {name}  driver={driver}"));
    }
    if wifi.is_empty() {
        r.log("  NO wifi interface exists");
        r.issue("no wlan device at all — the driver/firmware didn't bind (see the dmesg section of the report)");
    }

    r.section("unclaimed wifi-class hardware (any vendor)");
    if cmd::have("veloguard-wifi-autodetect") {
        let out = cmd::out(&["veloguard-wifi-autodetect", "--report"]);
        r.log(&out);
        if out.contains("UNCLAIMED") { r.issue("wifi hardware with no driver — run: sudo veloguard-wifi-autodetect"); }
    } else {
        r.log("  (veloguard-wifi-autodetect not on PATH)");
    }

    r.section("USB Realtek power (autosuspend must be 'on' = never suspend)");
    for d in realtek() {
        let get = |f: &str| files::read(format!("{d}/{f}")).trim_end_matches('\n').to_string();
        r.log(&format!("  0bda:{}  power/control={}", get("idProduct"), get("power/control")));
    }
}

/// Does any file under conf.d name a wifi.backend? The lines go into the report.
fn backend_pinned(r: &Report, dir: &Path) -> bool {
    let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    let mut pinned = false;
    for e in entries {
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            pinned |= backend_pinned(r, &e.path());
        } else if kind.is_file() {
            for line in files::read(e.path()).lines().filter(|l| names_backend(l)) {
                r.keep(format!("{line}\n").as_bytes());
                pinned = true;
            }
        }
    }
    pinned
}

fn names_backend(line: &str) -> bool {
    line.match_indices("wifi").any(|(i, m)| {
        let mut rest = line[i + m.len()..].chars();
        rest.next().is_some() && rest.as_str().starts_with("backend")
    })
}

fn software(r: &mut Report) {
    r.section("services that fight NetworkManager (should be masked/inactive)");
    for s in ["ModemManager", "iwd", "systemd-networkd"] {
        let enabled = first_line(cmd::out(&["systemctl", "is-enabled", s]));
        let active = first_line(cmd::out(&["systemctl", "is-active", s]));
        r.log(&format!("  {s}: {} / {}", if enabled.is_empty() { "absent" } else { &enabled }, if active.is_empty() { "inactive" } else { &active }));
        if active == "active" { r.issue(format!("{s} is running — it fights NetworkManager over the radio (sudo systemctl mask --now {s})")); }
    }

    r.section("NetworkManager Wi-Fi backend");
    if !backend_pinned(r, Path::new("/etc/NetworkManager/conf.d")) {
        r.issue("no wifi.backend pinned — without wpa_supplicant every network shows as 'open' and auth silently fails");
    }
}

fn routing(r: &mut Report) {
    r.section("routing sanity (VPN black-hole check)");
    r.show(&["ip", "route", "show", "default"]);
    let links = first_line(cmd::out(&["ip", "-br", "link", "show", "type", "wireguard"]));
    let tunnel = links.split_whitespace().next().unwrap_or("").split('@').next().unwrap_or("").to_string();
    if !tunnel.is_empty() { r.log(&format!("  active WireGuard tunnel: {tunnel}")); }
    if TcpStream::connect_timeout(&SocketAddr::from(([1, 1, 1, 1], 443)), Duration::from_secs(3)).is_err() {
        r.log("  no internet reachability right now");
        if !tunnel.is_empty() { r.issue(format!("no connectivity WHILE a WireGuard tunnel is up — black-holed (sudo wg-quick down {tunnel})")); }
    }
}

fn kernel_messages(r: &mut Report) {
    r.section("kernel messages (wifi)");
    if cmd::is_root() {
        let all = cmd::out(&["dmesg"]);
        let ours = |l: &&str| ["rtw", "firmware", "cfg80211", "wlan", "deauth"].iter().any(|w| l.to_ascii_lowercase().contains(w));
        let lines: String = all.lines().filter(ours).map(|l| format!("{l}\n")).collect();
        r.tee(last(&lines, 40).as_bytes());
    } else {
        r.log("  (run with sudo to capture dmesg — driver + firmware errors live there)");
    }
    let journal = cmd::out(&["journalctl", "-u", "NetworkManager", "-b", "--no-pager"]);
    if !journal.is_empty() { r.keep(last(&format!("{journal}\n"), 30).as_bytes()); }
    r.log("  (last 30 NetworkManager journal lines saved to the report)");
}

fn fix(r: &Report) -> Result<(), i32> {
    r.section("FIX MODE");
    if !cmd::is_root() {
        r.log("  --fix needs root: sudo veloguard-wifi-doctor --fix");
        return Err(1);
    }
    let (rc, said) = cmd::get(&["rfkill", "unblock", "all"]);
    if !said.is_empty() { println!("{said}"); }
    if rc == 0 { r.log("  rfkill unblock all ✓"); }
    for d in realtek() { let _ = std::fs::write(format!("{d}/power/control"), "on\n"); }
    r.log("  USB Realtek autosuspend disabled ✓");
    for i in cmd::out(&["wg", "show", "interfaces"]).split_whitespace() {
        if cmd::ok(&["wg-quick", "down", i]) { r.log(&format!("  stale tunnel {i} torn down ✓")); }
    }
    if cmd::run(&["systemctl", "restart", "NetworkManager"]) == 0 { r.log("  NetworkManager restarted ✓"); }
    cmd::sleep(4.0);
    let rescan = cmd::out(&["nmcli", "device", "wifi", "rescan"]);
    if !rescan.is_empty() { println!("{rescan}"); }
    cmd::sleep(3.0);
    r.section("networks visible after fix");
    let list = cmd::out(&["nmcli", "device", "wifi", "list"]);
    if !list.is_empty() { r.tee(list.lines().take(8).map(|l| format!("{l}\n")).collect::<String>().as_bytes()); }
    Ok(())
}

pub fn main(args: &[String]) -> i32 {
    let fixing = args.first().is_some_and(|a| a == "--fix");
    // Never a fixed name in /tmp when we may be root (`sudo … --fix`): another
    // user could plant it first. Root writes under /var/log, users under $HOME.
    let mut path = if cmd::is_root() { "/var/log/veloguard-wifi-report.txt".to_string() } else { format!("{}/veloguard-wifi-report.txt", cmd::env_or("HOME", "/tmp")) };
    if let Err(e) = std::fs::File::create(&path) {
        eprintln!("veloguard-wifi-doctor: {path}: {e}");
        path = "/dev/null".into();
    }
    let mut r = Report { path, issues: Vec::new() };

    r.section("VeloGuardOS build");
    let stamp = "/etc/veloguard-build";
    if Path::new(stamp).is_file() {
        r.tee(&std::fs::read(stamp).unwrap_or_default());
    } else {
        r.log("(no build stamp — this image predates 2026-06-11; older ISOs have KNOWN");
        r.log(" Wi-Fi bugs (no wpa_supplicant backend, radio flapping). Reflash the newest.)");
    }
    radios(&mut r);
    hardware(&mut r);
    software(&mut r);
    routing(&mut r);
    kernel_messages(&mut r);
    if fixing && let Err(rc) = fix(&r) { return rc; }

    r.section("DIAGNOSIS");
    if r.issues.is_empty() {
        r.log("  no structural problem found. To connect:");
        r.log("    nmcli device wifi rescan && nmcli device wifi list");
        r.log("    nmcli device wifi connect \"<SSID>\" --ask");
    } else {
        for i in &r.issues { r.log(&format!("  ✗ {i}")); }
        if !fixing { r.log("  → run: sudo veloguard-wifi-doctor --fix"); }
    }
    r.log("");
    r.log(&format!("full report: {}  — attach this file when asking for help", r.path));
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_looked_for() {
        assert!(names_backend("wifi.backend=wpa_supplicant") && names_backend("# wifi_backend") && !names_backend("wifibackend") && !names_backend("wifi.scan"));
        assert_eq!(last("a\nb\nc\n", 2), "b\nc\n");
    }
}
