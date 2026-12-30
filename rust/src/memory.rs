//! The guard's memory — what's trusted, and what was decided before.
//!
//! One SQLite file, memory.db, beside the rest of the guard's state: networks
//! and processes with their trust, preferences, and a log of decisions. Exact
//! lookups for the yes/no facts, and `recall` over the log for "have we seen
//! something like this before?" (ranked by shared words, rare ones first —
//! what an optional ChromaDB did before, now always there and without Python).
//!
//! It goes through the `sqlite3` program, which every Arch system has (pacman's
//! own gnupg needs its package), rather than a C library built into a static
//! binary. Every value travels as a hex blob: no quoting to get wrong.

use crate::{state, sys};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

pub const TRUST: &[&str] = &["trusted", "untrusted", "blocked", "unknown"];

const SCHEMA: &str = "PRAGMA journal_mode=WAL;
CREATE TABLE IF NOT EXISTS networks(
  id TEXT PRIMARY KEY, ssid TEXT, bssid TEXT, security TEXT, trust TEXT NOT NULL, updated REAL NOT NULL);
CREATE TABLE IF NOT EXISTS processes(
  id TEXT PRIMARY KEY, name TEXT, path TEXT, trust TEXT NOT NULL, updated REAL NOT NULL);
CREATE TABLE IF NOT EXISTS prefs(key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE IF NOT EXISTS decisions(
  ts REAL NOT NULL, kind TEXT, subject TEXT, decision TEXT, note TEXT);
";

pub fn db() -> PathBuf {
    state::state_dir().join("memory.db")
}

/// A value as SQL: hex, so nothing in it can be SQL.
fn q(v: Option<&str>) -> String {
    match v {
        None => "NULL".into(),
        Some(s) => format!("CAST(X'{}' AS TEXT)", s.bytes().filter(|b| *b != 0).map(|b| format!("{b:02x}")).collect::<String>()),
    }
}

/// Run `sql` and give back the rows of its last SELECT.
fn sql(sql: &str) -> Result<Vec<Value>, String> {
    let f = db();
    // Private before SQLite makes its WAL files (they get the database's mode):
    // network trust, process verdicts and decisions are nobody else's business.
    // The system store's folder is traversable by path (see tmpfiles.d), so the
    // file itself has to say no.
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(&f)
        .map_err(|e| format!("can't open the guard's memory {}: {e}", f.display()))?;
    let _ = std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600));
    let exe = if sys::executable("/usr/bin/sqlite3") { "/usr/bin/sqlite3" } else { "sqlite3" };
    let path = f.to_string_lossy();
    let d = sys::capture(&mut sys::command(&[exe, "-init", "/dev/null", "-batch", "-bail", "-json", "-cmd", ".timeout 5000", &path]),
                         Some(format!("{SCHEMA}{sql}\n").as_bytes()), Some(Duration::from_secs(20)))
        .map_err(|e| format!("the guard's memory needs sqlite3 ({e})"))?;
    if !d.ok() {
        return Err(format!("the guard's memory {}: {}", f.display(), sys::clip(&d.complaint(), 300)));
    }
    // each statement with rows prints one array; the first is the PRAGMA's
    let rows: Vec<Value> = serde_json::Deserializer::from_slice(&d.out).into_iter::<Value>().filter_map(Result::ok).collect();
    Ok(match rows.len() { 0 | 1 => vec![], _ => rows.last().and_then(Value::as_array).cloned().unwrap_or_default() })
}

fn one(query: &str) -> Result<Option<String>, String> {
    Ok(sql(query)?.first().and_then(|r| r.get("v")).and_then(Value::as_str).map(String::from))
}

// --- networks ------------------------------------------------------------------

/// The access point's MAC identifies a network; its name is the label.
fn net_id(ssid: Option<&str>, bssid: Option<&str>) -> String {
    bssid.filter(|b| !b.is_empty()).or(ssid.filter(|s| !s.is_empty())).unwrap_or("?").to_lowercase()
}

fn check_trust(t: &str) -> Result<(), String> {
    if TRUST.contains(&t) { Ok(()) } else { Err(format!("trust is one of {}", TRUST.join(", "))) }
}

pub fn set_network_trust(ssid: Option<&str>, bssid: Option<&str>, security: Option<&str>, trust: &str) -> Result<(), String> {
    check_trust(trust)?;
    sql(&format!("INSERT INTO networks(id,ssid,bssid,security,trust,updated) VALUES({},{},{},{},{},{}) \
                  ON CONFLICT(id) DO UPDATE SET trust=excluded.trust, updated=excluded.updated, ssid=excluded.ssid, \
                  security=excluded.security;",
                 q(Some(&net_id(ssid, bssid))), q(ssid), q(bssid), q(security), q(Some(trust)), sys::now())).map(|_| ())
}

pub fn network_trust(ssid: Option<&str>, bssid: Option<&str>) -> Result<Option<String>, String> {
    one(&format!("SELECT trust AS v FROM networks WHERE id={};", q(Some(&net_id(ssid, bssid)))))
}

// --- processes -----------------------------------------------------------------

pub fn set_process_trust(key: &str, name: Option<&str>, path: Option<&str>, trust: &str) -> Result<(), String> {
    check_trust(trust)?;
    sql(&format!("INSERT INTO processes(id,name,path,trust,updated) VALUES({},{},{},{},{}) \
                  ON CONFLICT(id) DO UPDATE SET trust=excluded.trust, updated=excluded.updated;",
                 q(Some(key)), q(name), q(path), q(Some(trust)), sys::now())).map(|_| ())
}

pub fn process_trust(key: &str) -> Result<Option<String>, String> {
    one(&format!("SELECT trust AS v FROM processes WHERE id={};", q(Some(key))))
}

// --- preferences and the decision log --------------------------------------------

pub fn set_pref(key: &str, value: &str) -> Result<(), String> {
    sql(&format!("INSERT INTO prefs(key,value) VALUES({},{}) ON CONFLICT(key) DO UPDATE SET value=excluded.value;",
                 q(Some(key)), q(Some(value)))).map(|_| ())
}

pub fn pref(key: &str, default: &str) -> String {
    one(&format!("SELECT value AS v FROM prefs WHERE key={};", q(Some(key)))).ok().flatten().unwrap_or_else(|| default.to_string())
}

pub fn log_decision(kind: &str, subject: &str, decision: &str, note: &str) -> Result<(), String> {
    sql(&format!("INSERT INTO decisions(ts,kind,subject,decision,note) VALUES({},{},{},{},{});",
                 sys::now(), q(Some(kind)), q(Some(subject)), q(Some(decision)), q(Some(note)))).map(|_| ())
}

fn words(s: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    for w in s.to_lowercase().split(|c: char| !(c.is_alphanumeric() || ".:-_".contains(c))) {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        if w.chars().count() > 1 {
            out.insert(w.to_string()); // 203.0.113.10, wired:aa:bb, my-wifi: whole…
        }
        out.extend(w.split(|c: char| !c.is_alphanumeric()).filter(|p| p.chars().count() > 2).map(String::from)); // …and in parts
    }
    out
}

/// Past decisions like `query`, the closest first (the newest first among equals).
pub fn recall(query: &str, n: usize) -> Result<Vec<String>, String> {
    let rows = sql("SELECT kind, subject, decision, note FROM decisions ORDER BY ts DESC LIMIT 5000;")?;
    let t = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let docs: Vec<String> = rows.iter()
        .map(|r| format!("{}: {} -> {}. {}", t(r, "kind"), t(r, "subject"), t(r, "decision"), t(r, "note")).trim_end().to_string()).collect();
    Ok(rank(query, &docs, n))
}

fn rank(query: &str, docs: &[String], n: usize) -> Vec<String> {
    let want = words(query);
    let have: Vec<HashSet<String>> = docs.iter().map(|d| words(d)).collect();
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for d in &have {
        for w in d { *seen.entry(w).or_default() += 1; }
    }
    let idf = |w: &str| (1.0 + docs.len() as f64 / (1.0 + *seen.get(w).unwrap_or(&0) as f64)).ln();
    let same = |a: &str, b: &str| { // "honeypots" finds "honeypot"
        let common = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
        common >= 5 && common * 4 >= a.chars().count().max(b.chars().count()) * 3
    };
    let mut scored: Vec<(f64, usize)> = have.iter().enumerate().map(|(i, d)| {
        let s: f64 = want.iter().map(|w| if d.contains(w) { idf(w) } else {
            d.iter().filter(|x| same(w, x)).map(|x| idf(x) * 0.6).fold(0.0, f64::max) }).sum();
        (s, i)
    }).filter(|(s, _)| *s > 0.0).collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut out: Vec<String> = Vec::new();
    for (_, i) in scored {
        if !out.contains(&docs[i]) { out.push(docs[i].clone()); }
        if out.len() == n { break; }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_never_sql() {
        assert_eq!(q(None), "NULL");
        assert_eq!(q(Some("a'b")), "CAST(X'612762' AS TEXT)");
        assert_eq!(q(Some("")), "CAST(X'' AS TEXT)");
    }

    #[test]
    fn a_network_is_its_access_point_or_its_name() {
        assert_eq!(net_id(Some("Cafe"), Some("AA:BB:CC:00:11:22")), "aa:bb:cc:00:11:22");
        assert_eq!(net_id(Some("Cafe"), None), "cafe");
        assert_eq!(net_id(Some("Cafe"), Some("")), "cafe");
        assert_eq!(net_id(None, None), "?");
    }

    #[test]
    fn recall_ranks_by_the_words_that_matter() {
        let docs: Vec<String> = ["network: Cafe -> untrusted. open network", "honeypot: 203.0.113.9 -> captured. ssh 120B",
                                 "network: Home -> trusted. you trusted this network before", "honeypot: 203.0.113.9 -> captured. ssh 120B",
                                 "honeypot: 198.51.100.4 -> captured. telnet 12B"].iter().map(|s| s.to_string()).collect();
        assert_eq!(rank("what did 203.0.113.9 do?", &docs, 5)[0], docs[1]);
        let r = rank("honeypots ssh", &docs, 5);
        assert_eq!((r[0].as_str(), r.len()), (docs[1].as_str(), 2)); // the same line once
        assert_eq!(rank("Home", &docs, 1), [docs[2].clone()]);
        assert!(rank("zebra", &docs, 5).is_empty() && rank("", &docs, 5).is_empty());
    }
}
