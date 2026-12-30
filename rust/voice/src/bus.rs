//! The pop-ups' line: one socket, JSON lines both ways. Every pop-up (Quickshell,
//! the GNOME extension, `veloguard-voice stream`) subscribes; a slow or dead one
//! is dropped — it never stalls the microphone.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Where events go: {"type": what, …}.
pub trait Out: Send + Sync {
    fn emit(&self, what: &str, more: Value);
}

fn event(what: &str, more: Value) -> Value {
    let mut e = json!({"type": what});
    for (k, v) in more.as_object().cloned().unwrap_or_default() { e[k] = v; }
    e
}

pub const COMMANDS: &[&str] = &["listen", "enroll", "cancel", "close", "forget", "status"];

#[derive(Default)]
struct Line {
    clients: Vec<(u64, UnixStream)>,
    next: u64,
    /// The last config and state: what a pop-up that connects now has missed.
    last: BTreeMap<String, Value>,
}

impl Line {
    fn send(c: &mut UnixStream, e: &Value) -> bool { c.write_all(format!("{e}\n").as_bytes()).is_ok() }
}

fn hold(l: &Mutex<Line>) -> MutexGuard<'_, Line> { l.lock().unwrap_or_else(|e| e.into_inner()) }

pub struct Bus { path: PathBuf, line: Arc<Mutex<Line>> }

impl Bus {
    /// The socket, and the commands that come in on it.
    pub fn open(path: &Path) -> std::io::Result<(Bus, Receiver<String>)> {
        if let Some(d) = path.parent() { std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?; }
        let _ = std::fs::remove_file(path);
        let srv = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        let (tx, rx) = channel();
        let line = Arc::new(Mutex::new(Line::default()));
        let shared = line.clone();
        std::thread::spawn(move || {
            for c in srv.incoming().flatten() { let _ = Bus::welcome(&shared, c, tx.clone()); }
        });
        Ok((Bus { path: path.into(), line }, rx))
    }

    fn welcome(line: &Arc<Mutex<Line>>, mut c: UnixStream, tx: Sender<String>) -> std::io::Result<()> {
        c.set_write_timeout(Some(Duration::from_millis(200)))?;
        let reads = c.try_clone()?;
        let mut l = hold(line);
        for e in l.last.values() {
            let mut e = e.clone();
            e["replay"] = true.into();
            if !Line::send(&mut c, &e) { return Ok(()); }
        }
        let id = l.next;
        l.next += 1;
        l.clients.push((id, c));
        drop(l);
        let line = line.clone();
        std::thread::spawn(move || {
            let mut r = BufReader::new(reads);
            loop {
                let mut b = vec![];
                match r.by_ref().take(4096).read_until(b'\n', &mut b) { Ok(n) if n > 0 => {} _ => break }
                let text = String::from_utf8_lossy(&b);
                let cmd = match serde_json::from_str::<Value>(&text) { Ok(v) => v["cmd"].as_str().unwrap_or("").to_string(), Err(_) => text.trim().to_string() };
                if COMMANDS.contains(&cmd.as_str()) && tx.send(cmd).is_err() { break; }
            }
            hold(&line).clients.retain(|(i, _)| *i != id);
        });
        Ok(())
    }
}

impl Out for Bus {
    fn emit(&self, what: &str, more: Value) {
        let e = event(what, more);
        let mut l = hold(&self.line);
        if what == "config" || what == "state" { l.last.insert(what.into(), e.clone()); }
        l.clients.retain_mut(|(_, c)| Line::send(c, &e) || { let _ = c.shutdown(std::net::Shutdown::Both); false });
    }
}

impl Drop for Bus {
    fn drop(&mut self) { let _ = std::fs::remove_file(&self.path); }
}

/// The same events, printed: `veloguard voice test`, in a terminal.
pub struct Printed;

impl Out for Printed {
    fn emit(&self, what: &str, more: Value) {
        if what != "level" { println!("{}", event(what, more)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reconnecting_popup_hears_the_last_state_marked_as_a_replay() {
        let d = veloguard::sys::TempDir::new("vg-bus-").unwrap();
        let path = d.join("run/voice.sock");
        let (bus, commands) = Bus::open(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        bus.emit("config", json!({"wake": "hey guard", "voiceid": true}));
        bus.emit("state", json!({"state": "listening"}));
        bus.emit("state", json!({"state": "answer"}));
        let mut c = UnixStream::connect(&path).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut read = || { let mut l = String::new(); r.read_line(&mut l).unwrap(); serde_json::from_str::<Value>(&l).unwrap() };
        assert_eq!(read(), json!({"type": "config", "wake": "hey guard", "voiceid": true, "replay": true}));
        assert_eq!(read(), json!({"type": "state", "state": "answer", "replay": true}));
        c.write_all(b"listen\n{\"cmd\": \"close\"}\nshutdown now\n{\"cmd\": 7}\n[1]\n{\"cmd\": \"forget\"}\n").unwrap();
        let got: Vec<String> = (0..3).map(|_| commands.recv_timeout(Duration::from_secs(5)).unwrap()).collect();
        assert_eq!(got, ["listen", "close", "forget"]); // the rest is ignored
        bus.emit("level", json!({"v": 0.5}));
        assert_eq!(read(), json!({"type": "level", "v": 0.5})); // live: no replay mark
        drop(bus);
        assert!(!path.exists());
    }

    #[test]
    fn a_popup_that_stopped_reading_is_dropped() {
        let d = veloguard::sys::TempDir::new("vg-bus-").unwrap();
        let (bus, _commands) = Bus::open(&d.join("voice.sock")).unwrap();
        bus.emit("state", json!({"state": "idle"}));
        let c = UnixStream::connect(d.join("voice.sock")).unwrap();
        BufReader::new(c.try_clone().unwrap()).read_line(&mut String::new()).unwrap(); // it's in; and reads no more
        let t = std::time::Instant::now();
        for _ in 0..200 { bus.emit("heard", json!({"text": "x".repeat(8000)})); }
        assert!(t.elapsed() < Duration::from_secs(3) && hold(&bus.line).clients.is_empty(), "{:?}", t.elapsed());
    }
}
