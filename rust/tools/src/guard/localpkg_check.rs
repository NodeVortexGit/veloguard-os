//! veloguard-localpkg-check — after every pacman transaction (the hook
//! 95-veloguard-localpkg.hook): can the packages pacman doesn't update itself —
//! VeloGuard's Hyprland fork, Albert — still load their libraries? Arch updates
//! libraries continuously; now and then one changes its ABI, and a program built
//! against the old one stops starting. The running session keeps working (it has
//! the old library mapped), so this says so BEFORE you log out.
use std::collections::BTreeSet;
use std::io::Read;

use crate::{cmd, files, glob};

fn is_heading(line: &str) -> bool {
    let Some((head, _)) = line.split_once(':') else { return false };
    let head = head.trim_end_matches(' ');
    let b = head.as_bytes();
    b.len() >= 2 && b[0].is_ascii_uppercase() && b[b.len() - 1].is_ascii_lowercase() && b.iter().all(|c| c.is_ascii_alphabetic() || *c == b' ')
        && line[head.len()..].trim_start_matches(' ').starts_with(": ")
}

/// A package's OPTIONAL dependencies that aren't installed (`pacman -Qi`): a
/// plugin linking one is meant not to load (Albert's calculator without
/// libqalculate) — not breakage.
fn optional_absent(info: &str) -> Vec<String> {
    let (mut on, mut absent) = (false, Vec::new());
    for mut line in info.lines() {
        if let Some(rest) = line.strip_prefix("Optional Deps") {
            on = true;
            let value = rest.trim_start_matches(' ').strip_prefix(':');
            line = value.map_or(line, |v| v.trim_start_matches(' '));
        }
        if on && is_heading(line) { on = false; }
        if !on { continue; }
        let line = line.trim_start_matches(' ');
        if line.ends_with("[installed]") || line == "None" { continue; }
        let name: String = line.split(':').next().unwrap_or("").chars().filter(|c| !matches!(c, ' ' | '\t')).collect();
        if !name.is_empty() { absent.push(name); }
    }
    absent
}

/// Does LIB come from an optional dependency that's absent?
fn expected(lib: &str, absent: &[String]) -> bool {
    let lib = lib.split(".so").next().unwrap_or("");
    absent.iter().any(|o| o == lib || Some(o.as_str()) == lib.strip_prefix("lib"))
}

fn program(path: &str) -> bool {
    let runs = std::ffi::CString::new(path).is_ok_and(|p| unsafe { libc::access(p.as_ptr(), libc::X_OK) == 0 }); // SAFETY: a C string that lives through the call
    let mut magic = Vec::new();
    runs && std::fs::metadata(path).is_ok_and(|m| m.is_file())
        && std::fs::File::open(path).and_then(|f| f.take(4).read_to_end(&mut magic)).is_ok()
        && magic.windows(3).any(|w| w == b"ELF")
}

fn missing_libraries(package: &str) -> BTreeSet<String> {
    let absent = optional_absent(&cmd::out(&["pacman", "-Qi", package]));
    let listed = cmd::out(&["pacman", "-Qlq", package]);
    let ours = |f: &&str| (f.starts_with("/usr/bin/") || f.starts_with("/usr/lib/")) && !f.ends_with(".debug");
    let mut missing = BTreeSet::new();
    for file in listed.lines().filter(ours).filter(|f| program(f)) {
        let ldd = cmd::out(&["ldd", file]);
        let found = ldd.lines().filter(|l| l.contains("not found")).filter_map(|l| l.split_whitespace().next());
        missing.extend(found.filter(|l| !expected(l, &absent)).map(str::to_string));
    }
    missing
}

pub fn main(_: &[String]) -> i32 {
    // "Foreign" (pacman -Qm) means "not in the sync databases". Without them —
    // the live ISO, the installer's target before it has mirrors — every package
    // is foreign, and this ran ldd over the whole system after each transaction
    // until the installer timed out. Nothing to compare against, nothing to check.
    let mut db = cmd::out(&["pacman-conf", "DBPath"]);
    if db.is_empty() { db = "/var/lib/pacman".into(); }
    if glob::files(format!("{}/sync/*.db", db.strip_suffix('/').unwrap_or(&db)).as_ref()).is_empty() { return 0; }

    let mut broken = Vec::new();
    for package in cmd::out(&["pacman", "-Qmq"]).lines().filter(|p| !p.is_empty()) {
        let missing = missing_libraries(package);
        if missing.is_empty() { continue; }
        broken.push(format!("{package}:  {} ", missing.into_iter().collect::<Vec<_>>().join(" ")));
    }
    let state = cmd::env_or("VELOGUARD_LOCALPKG_STATE", "/var/lib/veloguard/localpkg-broken");
    if broken.is_empty() {
        let _ = std::fs::remove_file(&state);
        return 0;
    }
    let list: String = broken.iter().map(|b| format!("{b}\n")).collect();
    if let Err(e) = std::fs::write(&state, &list) { eprintln!("veloguard-localpkg-check: {state}: {e}"); }
    eprintln!(":: VeloGuard: After this update these can't load their libraries — don't log out yet:");
    for b in &broken { eprintln!("::   {b}"); }
    let all = broken.join(" ");
    if all.contains("hyprland-multicursor") || all.contains("albert") {
        eprintln!(":: Fix: sudo veloguard-update apply --apply once a VeloGuard release carries the rebuild");
        eprintln!("::      (maintainers: iso/pkgs-src/rebuild.sh <package>)");
    }
    if all.contains("hyprland-multicursor") {
        eprintln!(":: Or switch to stock Hyprland right now (loses only the multi-cursor feature):");
        eprintln!("::      sudo pacman -S hyprland");
    }
    notify_desktop(list.trim_end_matches('\n'), &state);
    0
}

/// Tell the person at the desktop too.
fn notify_desktop(list: &str, state: &str) {
    let sessions = cmd::out(&["loginctl", "list-sessions", "--no-legend"]);
    let user = sessions.lines().next().and_then(|l| l.split_whitespace().nth(2)).unwrap_or("");
    if user.is_empty() || !cmd::ok(&["id", user]) { return; }
    let Some(account) = files::account(&cmd::out(&["id", "-u", user])) else { return };
    let bus = format!("DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{}/bus", account.uid);
    cmd::run(&["runuser", "-u", user, "--", "env", &bus, "notify-send", "-a", "VeloGuard", "-u", "critical",
               "Update: don't log out yet", &format!("{list}  — see: sudo cat {state}")]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_optional_dependencies_are_expected() {
        let info = "Name            : albert\nDepends On      : qt6-base\nOptional Deps   : libarchive: documentation plugin [installed]\n\
                    \x20                 libqalculate: calculator plugin\n                  python\nRequired By     : None\nDescription     : x: y\n";
        let absent = optional_absent(info);
        assert_eq!(absent, ["libqalculate", "python"]);
        assert!(expected("libqalculate.so.23", &absent) && expected("libpython.so", &absent) && !expected("libQt6Core.so.6", &absent));
        assert!(optional_absent("Optional Deps   : None\nRequired By     : None\n").is_empty());
    }
}
