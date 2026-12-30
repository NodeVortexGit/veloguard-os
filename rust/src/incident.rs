//! Incidents — what the guard caught, saved so a person (and the agent they
//! pick) can look into it, and announced on the desktop: a honeypot capture
//! with the brain's diagnosis, a process the guard quarantined, a guard file
//! that changed. One JSON file each, {id, ts, iso, kind, title, details}.
//!
//! Where: as root, ALWAYS the system store /var/lib/veloguard/incidents (dir
//! 0750 root:wheel, files 0640) — the one the desktop and the agents read, and
//! one a hardened unit can write. As a user: $VELOGUARD_STATE or
//! ~/.config/veloguard.
//!
//! Everything in an incident came from an attacker's traffic or a suspicious
//! program: it is DATA for the agent, framed as such wherever it is handed over.

use crate::{audit, sys};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::time::Duration;

const NOTIFY: &str = "/usr/local/bin/veloguard-notify";
pub const SYSTEM_STORE: &str = "/var/lib/veloguard/incidents";

fn wheel_gid() -> Option<u32> {
    let g = std::ffi::CString::new("wheel").ok()?;
    let gr = unsafe { libc::getgrnam(g.as_ptr()) };
    (!gr.is_null()).then(|| unsafe { (*gr).gr_gid })
}

pub fn store() -> PathBuf {
    if sys::euid() == 0 {
        PathBuf::from(std::env::var("VELOGUARD_INCIDENTS").unwrap_or_else(|_| SYSTEM_STORE.into()))
    } else {
        audit::state_dir().join("incidents")
    }
}

fn chown_wheel(p: &std::path::Path) {
    if sys::euid() == 0 {
        if let (Some(gid), Ok(c)) = (wheel_gid(), std::ffi::CString::new(p.as_os_str().as_encoded_bytes())) {
            unsafe { libc::chown(c.as_ptr(), 0, gid) };
        }
    }
}

/// Save one incident; Err says why (the caller still reports the finding).
/// `<stem>.json` — or `<stem>-2.json`, `-3`… when two land in the same second
/// (an id is the second it happened: the second one used to be lost).
fn create_unique(d: &std::path::Path, stem: &str) -> std::io::Result<(String, std::fs::File, PathBuf)> {
    for n in 1..1000 {
        let id = if n == 1 { stem.to_string() } else { format!("{stem}-{n}") };
        let f = d.join(format!("{id}.json"));
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o640).open(&f) {
            Ok(fh) => return Ok((id, fh, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("999 {stem} incidents in one second")))
}

pub fn save(kind: &str, title: &str, details: Value, notify: bool) -> Result<Value, String> {
    let ts = sys::now();
    let d = store();
    std::fs::create_dir_all(&d).map_err(|e| format!("can't create {}: {e}", d.display()))?;
    chown_wheel(&d);
    let mode = if sys::euid() == 0 && wheel_gid().is_some() { 0o750 } else { 0o700 };
    let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(mode));
    let (id, mut fh, f) = create_unique(&d, &format!("{}-{kind}", sys::strftime("%Y%m%d-%H%M%S", ts)))
        .map_err(|e| format!("can't write an incident in {}: {e}", d.display()))?;
    let inc = json!({"id": id, "ts": ts, "iso": sys::strftime("%Y-%m-%dT%H:%M:%S", ts), "kind": kind,
                     "title": title, "details": details});
    fh.write_all(serde_json::to_string_pretty(&inc).unwrap_or_default().as_bytes())
        .map_err(|e| format!("can't write {}: {e}", f.display()))?;
    chown_wheel(&f);
    if notify {
        announce(&inc);
    }
    Ok(inc)
}

/// Where incidents are read from: the system store first (when this person may
/// read it), then their own.
pub fn readable_dirs() -> Vec<PathBuf> {
    let system = if sys::euid() == 0 { store() } else { PathBuf::from(SYSTEM_STORE) };
    let own = audit::state_dir().join("incidents");
    let mut out: Vec<PathBuf> = Vec::new();
    for d in [system, own] {
        if d.is_dir() && sys::readable(&d.to_string_lossy()) && !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// Every saved incident's file.
pub fn all_files() -> Vec<PathBuf> {
    files_in(&readable_dirs())
}

fn files_in(dirs: &[PathBuf]) -> Vec<PathBuf> {
    dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flat_map(|rd| rd.flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json")).collect()
}

pub fn read(f: &std::path::Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()
}

fn latest_of(files: Vec<PathBuf>, n: usize) -> Vec<Value> {
    let mut rows: Vec<Value> = files.iter().filter_map(|f| read(f)).filter(Value::is_object).collect();
    let ts = |v: &Value| v["ts"].as_f64().unwrap_or(0.0);
    rows.sort_by(|a, b| ts(b).total_cmp(&ts(a)));
    rows.truncate(n);
    rows
}

/// The newest `n`, newest first.
pub fn latest(n: usize) -> Vec<Value> {
    latest_of(all_files(), n)
}

/// One by its id ("latest", or "": the newest).
pub fn get(id: &str) -> Option<Value> {
    if ["latest", ""].contains(&id) {
        return latest(1).pop();
    }
    all_files().iter().filter(|f| f.file_stem().is_some_and(|s| s == id)).find_map(|f| read(f))
}

/// For a person or an agent to read; the details cut at `limit` characters.
pub fn as_text(inc: &Value, limit: usize) -> String {
    let s = |k: &str| inc[k].as_str().unwrap_or("?");
    let mut body = serde_json::to_string_pretty(inc.get("details").unwrap_or(&json!({}))).unwrap_or_default();
    if body.chars().count() > limit {
        body = format!("{}\n…(truncated)", sys::head(&body, limit));
    }
    format!("[{}] {}: {}\n{body}", s("iso"), s("kind"), s("title"))
}

/// The user of the active local graphical session (for root callers).
pub fn session_user() -> Option<String> {
    let (_, out) = sys::run(&["loginctl", "list-sessions", "--no-legend"], Duration::from_secs(5));
    for line in out.lines() {
        let Some(sid) = line.split_whitespace().next() else { continue };
        let (_, props) = sys::run(&["loginctl", "show-session", sid, "-p", "Active", "-p", "Class", "-p", "Type",
                                    "-p", "Name", "-p", "Remote"], Duration::from_secs(5));
        let v: std::collections::HashMap<&str, &str> = props.lines().filter_map(|l| l.split_once('=')).collect();
        if v.get("Active") == Some(&"yes") && v.get("Class") == Some(&"user") && v.get("Remote") != Some(&"yes")
            && matches!(v.get("Type"), Some(&"wayland") | Some(&"x11")) {
            return v.get("Name").filter(|n| !n.is_empty()).map(|n| n.to_string());
        }
    }
    None
}

/// `veloguard watch` runs in that person's session: it has the agent write a
/// report and announces the incident itself.
fn responder_alive(uid: u32) -> bool {
    std::fs::metadata(format!("/run/user/{uid}/veloguard/responder.alive")).and_then(|m| m.modified())
        .ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < Duration::from_secs(60))
}

/// A desktop notification with "Investigate with <agent>". Never fails the save.
pub fn announce(inc: &Value) {
    if !std::path::Path::new(NOTIFY).exists() {
        return;
    }
    let id = inc["id"].as_str().unwrap_or("");
    let title = inc["title"].as_str().unwrap_or("");
    let mut cmd;
    if sys::euid() == 0 {
        let Some(user) = session_user() else { return };
        let Some(uid) = sys::uid_of(&user) else { return };
        if responder_alive(uid) {
            return;
        }
        cmd = std::process::Command::new("runuser");
        cmd.args(["-u", &user, "--", "env", &format!("DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{uid}/bus"),
                  &format!("XDG_RUNTIME_DIR=/run/user/{uid}"), "WAYLAND_DISPLAY=wayland-1",
                  "PATH=/usr/local/bin:/usr/bin", NOTIFY, "--incident", id, "VeloGuard caught something", title]);
    } else {
        if responder_alive(sys::uid()) {
            return;
        }
        cmd = std::process::Command::new(NOTIFY);
        cmd.args(["--incident", id, "VeloGuard caught something", title]);
    }
    use std::os::unix::process::CommandExt;
    let _ = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null()).process_group(0).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_in_one_second_both_kept() {
        let d = std::env::temp_dir().join(format!("vg-rs-inc-ids-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let ids: Vec<String> = (0..3).map(|_| create_unique(&d, "20261205-120000-integrity").unwrap().0).collect();
        assert_eq!(ids, ["20261205-120000-integrity", "20261205-120000-integrity-2", "20261205-120000-integrity-3"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_newest_first_and_a_broken_one_is_skipped() {
        let d = sys::TempDir::new("vg-rs-inc-read-").unwrap();
        for (id, ts) in [("a", 1.0), ("b", 3.0), ("c", 2.5)] {
            std::fs::write(d.join(&format!("{id}.json")), json!({"id": id, "ts": ts, "iso": "t", "kind": "k", "title": "T", "details": {"x": 1}}).to_string()).unwrap();
        }
        std::fs::write(d.join("broken.json"), "{").unwrap();
        std::fs::write(d.join("note.txt"), "{}").unwrap();
        let ids = |n| latest_of(files_in(&[d.0.clone()]), n).iter().map(|v| v["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!((ids(10), ids(1)), (vec!["b".into(), "c".into(), "a".into()], vec!["b".to_string()]));
        let t = as_text(&json!({"iso": "t", "kind": "k", "title": "T", "details": {"x": "я".repeat(50)}}), 20);
        assert!(t.starts_with("[t] k: T\n{") && t.ends_with("\n…(truncated)") && t.chars().count() < 60, "{t}");
    }

    #[test]
    fn saves_one_file_with_everything_in_it() {
        if sys::euid() == 0 {
            return; // would write the real system store
        }
        let dir = std::env::temp_dir().join(format!("vg-rs-inc-{}", std::process::id()));
        unsafe { std::env::set_var("VELOGUARD_STATE", &dir) };
        let inc = save("test", "a title", json!({"x": 1}), false).unwrap();
        let f = dir.join("incidents").join(format!("{}.json", inc["id"].as_str().unwrap()));
        let back: Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        for k in ["id", "ts", "iso", "kind", "title", "details"] {
            assert!(back.get(k).is_some(), "{k}");
        }
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o640);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
