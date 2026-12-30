//! The guard's audit trail: one JSON line per decision, hash-chained (zero
//! trust, assume breach) — each entry carries the hash of the one before it, so
//! editing or deleting a past entry breaks the chain, and `veloguard audit
//! verify` says where. The hash is over the text Python's json.dumps would give
//! (pyjson.rs): logs that began under the Python guard stay one chain.
//!
//! Location (first that applies):
//!   $VELOGUARD_AUDIT_LOG
//!   /var/log/veloguard/audit.log        when running as root
//!   <guard home>/audit.log              a writable dev checkout
//!   ~/.config/veloguard/audit.log       everyone else ($VELOGUARD_STATE overrides the dir)
//! Never panics: an unwritable log must not turn a decision into a crash.

use crate::{pyjson, sys};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static WARNED: AtomicBool = AtomicBool::new(false);

pub fn state_dir() -> PathBuf {
    if let Ok(d) = std::env::var("VELOGUARD_STATE") {
        if !d.is_empty() {
            let p = PathBuf::from(d);
            let _ = std::fs::create_dir_all(&p);
            return p;
        }
    }
    let base = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(sys::home()).join(".config"))
        .join("veloguard");
    let _ = std::fs::create_dir_all(&base);
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700));
    base
}

/// The unit tests': one per test (libtest runs each on a thread of its own).
#[cfg(test)]
pub fn log_path() -> PathBuf {
    let t = std::thread::current();
    let name: String = t.name().unwrap_or("test").chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    std::env::temp_dir().join(format!("veloguard-tests-{}/{name}.log", std::process::id()))
}

#[cfg(not(test))]
pub fn log_path() -> PathBuf {
    if let Ok(p) = std::env::var("VELOGUARD_AUDIT_LOG") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    if sys::euid() == 0 {
        return PathBuf::from("/var/log/veloguard/audit.log");
    }
    let home = crate::guard_home();
    let dev = home.join("audit.log");
    let writable = |p: &std::path::Path| {
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap_or_default();
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    };
    if writable(&home) && (!dev.exists() || writable(&dev)) {
        return dev;
    }
    state_dir().join("audit.log")
}

fn chain_hash(prev: &str, entry: &Map<String, Value>) -> String {
    let mut body = entry.clone();
    body.remove("hash");
    let text = unmark(pyjson::dumps(&Value::Object(body)));
    let mut h = Sha256::new();
    h.update(prev.as_bytes());
    h.update(b"\n");
    h.update(text.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A line of the log. Python wrote bytes that aren't UTF-8 (a file name) as
/// lone surrogates, "\udcff": valid in its JSON, not in ours. They're carried
/// through as marked text and written out again for the hash.
fn parse(line: &str) -> Option<Map<String, Value>> {
    let v = match serde_json::from_str::<Value>(line) {
        Ok(v) => v,
        Err(_) if line.contains("\\ud") => serde_json::from_str(&mark_lone(line)).ok()?,
        Err(_) => return None,
    };
    match v { Value::Object(m) => Some(m), _ => None }
}

const MARK: &str = "\\u0001lone";

fn mark_lone(line: &str) -> String {
    let unit = |s: &str| s.strip_prefix("\\u").and_then(|h| h.get(..4)).and_then(|h| u16::from_str_radix(h, 16).ok());
    let mut out = String::with_capacity(line.len() + 32);
    let mut rest = line;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let take = match unit(rest) {
            Some(0xd800..=0xdbff) if matches!(rest.get(6..).and_then(unit), Some(0xdc00..=0xdfff)) => 12, // a pair
            Some(u @ 0xd800..=0xdfff) => {
                out.push_str(&format!("{MARK}{u:04x}"));
                rest = &rest[6..];
                continue;
            }
            Some(_) => 6,
            None => 1 + rest[1..].chars().next().map_or(0, char::len_utf8), // \n, \", \\…
        };
        out.push_str(&rest[..take]);
        rest = &rest[take..];
    }
    out + rest
}

fn unmark(text: String) -> String {
    if text.contains(MARK) { text.replace(MARK, "\\u") } else { text }
}

fn last_hash(f: &mut std::fs::File) -> String {
    let size = f.seek(SeekFrom::End(0)).unwrap_or(0);
    let mut window = 65536;
    loop { // (an entry can be longer than any guess: a blocklist's worth of output)
        let _ = f.seek(SeekFrom::Start(size.saturating_sub(window)));
        let mut buf = Vec::new();
        let _ = f.read_to_end(&mut buf);
        for line in String::from_utf8_lossy(&buf).lines().rev() {
            if let Some(m) = parse(line) {
                return m.get("hash").and_then(|h| h.as_str()).unwrap_or("").to_string();
            }
        }
        if window >= size {
            return String::new();
        }
        window *= 16;
    }
}

/// Walk the chain: Ok(what was checked), Err(the first broken line). Entries
/// from before chaining began (no "hash") are skipped until the first one.
pub fn verify(path: &std::path::Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("can't read {} ({e})", path.display()))?;
    let (mut prev, mut checked) = (String::new(), 0usize);
    for (n, line) in String::from_utf8_lossy(&bytes).lines().enumerate().map(|(i, l)| (i + 1, l)) {
        let Some(e) = parse(line) else { return Err(format!("line {n}: not valid JSON — the log was edited")) };
        let text = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("");
        if !e.contains_key("hash") {
            if checked > 0 {
                return Err(format!("line {n}: an entry without a hash inside the chain — inserted?"));
            }
            continue;
        }
        if checked > 0 && text("prev") != prev {
            return Err(format!("line {n}: chain broken — an entry before it was changed or removed"));
        }
        if chain_hash(text("prev"), &e) != text("hash") {
            return Err(format!("line {n}: entry changed after it was written"));
        }
        prev = text("hash").to_string();
        checked += 1;
    }
    Ok(format!("ok — {checked} chained entries intact ({})", path.display()))
}

/// Append one decision to the chain.
pub fn record(entry: Value) {
    record_to(entry, &log_path())
}

pub fn record_to(entry: Value, path: &std::path::Path) {
    let mut e = Map::new();
    let t = sys::now();
    e.insert("ts".into(), Value::from(t));
    e.insert("iso".into(), Value::from(sys::strftime("%Y-%m-%dT%H:%M:%S", t)));
    e.insert("pid".into(), Value::from(std::process::id()));
    e.insert("uid".into(), Value::from(sys::uid()));
    if let Value::Object(m) = entry {
        for (k, v) in m {
            e.insert(k, v);
        }
    }
    let res = (|| -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut f = OpenOptions::new().read(true).append(true).create(true).mode(0o600).open(path)?;
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let prev = last_hash(&mut f);
        e.insert("prev".into(), Value::from(prev.clone()));
        let h = chain_hash(&prev, &e);
        e.insert("hash".into(), Value::from(h));
        let line = pyjson::dumps(&Value::Object(e.clone())) + "\n";
        f.write_all(line.as_bytes())?;
        Ok(())
    })();
    if let Err(err) = res {
        if !WARNED.swap(true, Ordering::SeqCst) {
            eprintln!("veloguard: audit log {} not writable ({err})", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn log(name: &str) -> (sys::TempDir, PathBuf) {
        let d = sys::TempDir::new(name).unwrap();
        let f = d.join("audit.log");
        (d, f)
    }

    #[test]
    fn a_change_anywhere_breaks_the_chain() {
        let (_d, f) = log("vg-rs-audit-");
        record_to(json!({"control": "test", "what": "Бг 😀 \"q\""}), &f);
        record_to(json!({"control": "test", "n": 2, "pct": 12.5}), &f);
        record_to(json!({"control": "test", "n": 3}), &f);
        assert!(verify(&f).unwrap().starts_with("ok — 3 chained entries intact"));
        let text = std::fs::read_to_string(&f).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let check = |t: String| { std::fs::write(&f, t).unwrap(); verify(&f).unwrap_err() };
        assert!(check(text.replace("12.5", "13.5")).starts_with("line 2: entry changed"));
        assert!(check(format!("{}\n{}\n", lines[0], lines[2])).starts_with("line 2: chain broken"));
        assert!(check(format!("{}\n{{\"a\": 1}}\n{}\n", lines[0], lines[1])).starts_with("line 2: an entry without a hash"));
        assert!(check(format!("{}\nrubbish\n", lines[0])).starts_with("line 2: not valid JSON"));
        assert!(verify(std::path::Path::new("/no/such/log")).is_err());
    }

    #[test]
    fn a_log_the_python_guard_wrote_is_the_same_chain() {
        // written by guardd/audit.py: an entry from before chaining, exact
        // timestamps, text of every kind, bytes that aren't UTF-8
        let (_d, f) = log("vg-rs-audit-py-");
        std::fs::write(&f, include_str!("audit_python.log")).unwrap();
        assert!(verify(&f).unwrap().starts_with("ok — 4 chained entries intact"), "{:?}", verify(&f));
        record_to(json!({"control": "test", "engine": "rust"}), &f); // after an entry only Python's JSON allows
        assert!(verify(&f).unwrap().starts_with("ok — 5 chained entries intact"), "{:?}", verify(&f));
        let t = std::fs::read_to_string(&f).unwrap();
        std::fs::write(&f, t.replace("\\udcff", "\\udcfe")).unwrap();
        assert!(verify(&f).unwrap_err().contains("entry changed after it was written"));
    }

    #[test]
    fn a_very_long_entry_doesnt_break_what_follows() {
        let (_d, f) = log("vg-rs-audit-long-");
        record_to(json!({"control": "test", "output": "203.0.113.1 ".repeat(20000)}), &f);
        record_to(json!({"control": "test"}), &f);
        assert!(verify(&f).unwrap().contains("2 chained entries"));
    }

    #[test]
    fn a_log_that_cant_be_written_never_stops_the_guard() {
        record_to(json!({"x": 1}), std::path::Path::new("/proc/definitely/not/writable.log"));
    }
}
