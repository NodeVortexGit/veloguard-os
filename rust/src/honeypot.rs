//! Decoy honeypot — fake services that bait attackers and record what they do.
//!
//! Fake SSH/HTTP/Telnet/FTP listeners with plausible banners; whatever the
//! visitor sends goes to a capture log in RAM. The guard can then block the
//! source and the AI analyst can diagnose the attack. High ports (2222, 8080,
//! 2323), so it needs no root; nftables sends the real ones there
//! (veloguard-honeypot-net).
//!
//! It faces attackers, so everything an attacker controls is bounded: how long
//! a session lasts, how many there are, how much is kept.

use crate::{state, sys};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RAM_DIR: &str = "/run/veloguard/honeypot"; // /run is tmpfs == RAM (root)
const SESSION: Duration = Duration::from_secs(10); // per connection (slowloris)
const IDLE: Duration = Duration::from_millis(2500);
const MAX_SESSIONS: usize = 64;
const MAX_READ: usize = 8192;
const MAX_LOG: u64 = 16 << 20; // the log lives in RAM: rotated past 16 MiB

pub type OnCapture = Arc<dyn Fn(&Value) + Send + Sync>;

/// (service, banner) by the decoy port we listen on.
fn decoy(port: u16) -> (&'static str, Option<&'static [u8]>) {
    match port {
        2222 => ("ssh", Some(b"SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.4\r\n")),
        2323 => ("telnet", Some(b"\r\nUbuntu 22.04 LTS\r\nlogin: ")),
        8080 => ("http", None),
        2121 => ("ftp", Some(b"220 ProFTPD Server ready.\r\n")),
        _ => ("generic", None),
    }
}

/// The RAM folder; the per-user state folder when /run isn't ours to write.
pub fn capture_dir() -> PathBuf {
    let ram = PathBuf::from(RAM_DIR);
    if std::fs::create_dir_all(&ram).is_ok() && sys::read_write(RAM_DIR) {
        return ram;
    }
    let d = state::state_dir().join("honeypot");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn persist(dir: &Path, cap: &Value) {
    static LOCK: Mutex<()> = Mutex::new(());
    let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = dir.join("captures.jsonl");
    if std::fs::metadata(&f).is_ok_and(|m| m.len() > MAX_LOG) {
        let _ = std::fs::rename(&f, dir.join("captures.jsonl.1")); // one older generation
    }
    use std::os::unix::fs::OpenOptionsExt;
    if let Ok(mut o) = std::fs::OpenOptions::new().append(true).create(true).mode(0o644).open(&f) {
        let _ = o.write_all(format!("{cap}\n").as_bytes());
    }
}

fn session(mut s: TcpStream, port: u16, dir: &Path, on_capture: Option<&OnCapture>, limit: Duration) {
    let (service, banner) = decoy(port);
    let peer = s.peer_addr().ok();
    let start = Instant::now();
    let _ = s.set_write_timeout(Some(IDLE));
    if let Some(b) = banner {
        if s.write_all(b).is_err() { return; }
    }
    let mut data = Vec::new();
    let mut buf = [0u8; 2048];
    // 2.5 s per read alone let a byte-every-2-seconds client hold the thread
    // for hours; the session's own deadline bounds it.
    while data.len() < MAX_READ {
        let Some(left) = limit.checked_sub(start.elapsed()).filter(|d| !d.is_zero()) else { break };
        let _ = s.set_read_timeout(Some(left.min(IDLE)));
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => data.extend_from_slice(&buf[..n]),
        }
    }
    data.truncate(MAX_READ);
    let t = sys::now();
    let cap = json!({"ts": t, "iso": sys::strftime("%Y-%m-%dT%H:%M:%S", t), "service": service, "dst_port": port,
                     "src_ip": peer.map(|p| p.ip().to_string()).unwrap_or_default(), "src_port": peer.map(|p| p.port()).unwrap_or(0),
                     "bytes": data.len(), "data": sys::backslashed(&data)});
    drop(s); // hang up first: the analysis can take minutes
    persist(dir, &cap);
    if let Some(f) = on_capture {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&cap)));
    }
}

/// Answer on `l` forever, each visitor on a thread of its own (at most
/// MAX_SESSIONS at once: a flood is dropped, not queued).
fn listen(l: TcpListener, port: u16, dir: PathBuf, on_capture: Option<OnCapture>, limit: Duration) {
    static OPEN: AtomicUsize = AtomicUsize::new(0);
    struct Slot;
    impl Drop for Slot { fn drop(&mut self) { OPEN.fetch_sub(1, Ordering::SeqCst); } }
    for s in l.incoming() {
        let Ok(s) = s else { std::thread::sleep(Duration::from_millis(100)); continue };
        if OPEN.fetch_add(1, Ordering::SeqCst) >= MAX_SESSIONS {
            OPEN.fetch_sub(1, Ordering::SeqCst);
            continue; // (dropped: closed)
        }
        let slot = Slot;
        let (dir, cb) = (dir.clone(), on_capture.clone());
        let _ = std::thread::Builder::new().spawn(move || {
            let _slot = slot;
            session(s, port, &dir, cb.as_ref(), limit);
        });
    }
}

/// Start a decoy on each port and stay until stopped.
pub fn run(ports: &[u16], on_capture: Option<OnCapture>) {
    let dir = capture_dir();
    let mut up = Vec::new();
    for port in ports {
        match TcpListener::bind(("0.0.0.0", *port)) {
            Err(e) => println!("  ! could not bind port {port}: {e}"),
            Ok(l) => {
                println!("  decoy up: {} on :{port}", decoy(*port).0);
                let (d, cb, p) = (dir.clone(), on_capture.clone(), *port);
                up.push(std::thread::spawn(move || listen(l, p, d, cb, SESSION)));
            }
        }
    }
    if up.is_empty() {
        println!("  no decoys running.");
        return;
    }
    println!("  captures → {}/captures.jsonl   (Ctrl-C to stop)", dir.display());
    for t in up { let _ = t.join(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_visitor_is_recorded_and_a_slow_one_cut_off() {
        let d = sys::TempDir::new("vg-rs-pot-").unwrap();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        let dir = d.0.clone();
        std::thread::spawn(move || listen(l, 2222, dir, Some(Arc::new(move |c: &Value| { let _ = tx.lock().unwrap().send(c.clone()); })),
                                          Duration::from_millis(1200)));
        let mut s = TcpStream::connect(at).unwrap();
        s.write_all(b"root:toor\xff\n").unwrap();
        let mut hello = [0u8; 8];
        s.read_exact(&mut hello).unwrap();
        assert_eq!(&hello, b"SSH-2.0-");
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let c = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!((c["service"].as_str(), c["src_ip"].as_str(), c["data"].as_str()), (Some("ssh"), Some("127.0.0.1"), Some("root:toor\\xff\n")));
        // one byte at a time, forever: cut at the session's deadline
        let t = Instant::now();
        let mut slow = TcpStream::connect(at).unwrap();
        std::thread::spawn(move || while slow.write_all(b"x").is_ok() { std::thread::sleep(Duration::from_millis(100)); });
        let c = rx.recv_timeout(Duration::from_secs(8)).unwrap();
        assert!(t.elapsed() < Duration::from_secs(4) && c["bytes"].as_u64().unwrap() > 3, "{:?} {c}", t.elapsed());
        let log = std::fs::read_to_string(d.join("captures.jsonl")).unwrap();
        assert_eq!(log.lines().count(), 2);
    }
}
