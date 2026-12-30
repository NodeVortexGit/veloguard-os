//! veloguard-kimi-usage — Kimi Code's plan usage, for the bar and the quick panel.
//!
//! Kimi Code reports its quota (the 5-hour session, the week, the month) only
//! through its own local server. So, at most every few minutes (veloguard-ai-usage
//! asks), this:
//!
//!   1. starts `kimi web --no-open` on a free port on 127.0.0.1 (this machine
//!      only; never --host, never --dangerous-bypass-auth),
//!   2. takes the bearer token from that server's own startup output — the token
//!      of the server we just started, nothing else is read,
//!   3. asks it GET /api/v1/oauth/usage,
//!   4. stops the server and writes ~/.cache/veloguard/usage/kimi.json (0600):
//!        {"updated": ISO, "usages": {...}}    or    {"updated": ISO, "error": "..."}
//!
//! The person approved this (2026-11-15). Nothing leaves the machine except what
//! Kimi Code itself sends to Kimi to answer the usage question.
//!
//!   veloguard-kimi-usage            # refresh now (one at a time — a lock)
//!   veloguard-kimi-usage --print    # and print the result
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::util::{dumps, home, iso_now, own_session, which, write_atomic};

fn cache() -> PathBuf {
    home().join(".cache/veloguard/usage")
}

/// The quota table, wherever this Kimi version nests it ({limit5h: {usedRatio,
/// resetAt}, …}).
fn find_usages(v: &Value, depth: usize) -> Option<&Map<String, Value>> {
    if depth > 6 {
        return None;
    }
    match v {
        Value::Object(o) => match o.get("usages") {
            Some(Value::Object(u)) if !u.is_empty() => Some(u),
            _ => o.values().find_map(|x| find_usages(x, depth + 1)),
        },
        Value::Array(a) => a.iter().find_map(|x| find_usages(x, depth + 1)),
        _ => None,
    }
}

/// "  Token:   abc…" in the server's startup output.
fn token_in(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let t = l.trim_start().strip_prefix("Token:")?;
        if !t.starts_with(char::is_whitespace) {
            return None;
        }
        t.split_whitespace().next().map(str::to_string)
    })
}

/// GET from our own loopback server: (status, body).
fn get(port: u16, path: &str, token: &str) -> std::io::Result<(u16, Vec<u8>)> {
    let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string());
    if token.bytes().any(|b| b < 0x21 || b > 0x7e) {
        return Err(bad("not a token"));
    }
    let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    s.set_read_timeout(Some(Duration::from_secs(20)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    let ask = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    s.write_all(ask.as_bytes())?;
    let mut raw = Vec::new();
    s.take(4 << 20).read_to_end(&mut raw)?;
    let cut = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| bad("no HTTP reply"))?;
    let head = String::from_utf8_lossy(&raw[..cut]).to_ascii_lowercase();
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or_else(|| bad("no HTTP status"))?;
    let body = &raw[cut + 4..];
    if !head.lines().any(|l| l.starts_with("transfer-encoding:") && l.contains("chunked")) {
        return Ok((status, body.to_vec()));
    }
    let (mut out, mut rest) = (Vec::new(), body);
    loop {
        let eol = rest.windows(2).position(|w| w == b"\r\n").ok_or_else(|| bad("a broken chunk"))?;
        let size = String::from_utf8_lossy(&rest[..eol]);
        let n = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16).map_err(|_| bad("a broken chunk"))?;
        rest = &rest[eol + 2..];
        if n == 0 {
            return Ok((status, out));
        }
        out.extend_from_slice(rest.get(..n).ok_or_else(|| bad("a broken chunk"))?);
        rest = rest.get(n + 2..).ok_or_else(|| bad("a broken chunk"))?;
    }
}

/// The server and whatever it started.
struct Server {
    child: Child,
    work: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let group = self.child.id() as i32;
        // SAFETY: kill(2) on the session we created for this child
        unsafe { libc::killpg(group, libc::SIGTERM) };
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end && matches!(self.child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(30));
        }
        // SAFETY: as above; already gone is fine
        unsafe { libc::killpg(group, libc::SIGKILL) };
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.work);
    }
}

fn workspace() -> std::io::Result<PathBuf> {
    let t = std::env::temp_dir().join("veloguard-kimi-XXXXXX");
    let mut name = t.to_string_lossy().into_owned().into_bytes();
    name.push(0);
    // SAFETY: mkdtemp rewrites the X's in the NUL-terminated buffer we own
    if unsafe { libc::mkdtemp(name.as_mut_ptr().cast()) }.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    name.pop();
    Ok(PathBuf::from(String::from_utf8_lossy(&name).into_owned()))
}

fn ask(kimi: &Path) -> std::io::Result<Value> {
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?.port();
    let work = workspace()?; // the server's workspace: empty
    let log = work.join("server.out");
    let out = std::fs::File::create(&log)?;
    let child = own_session(
        Command::new(kimi)
            .args(["web", "--no-open", "--port", &port.to_string()])
            .current_dir(&work)
            .stdin(Stdio::null())
            .stdout(out.try_clone()?)
            .stderr(out),
    )
    .spawn()
    .inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&work);
    })?;
    let mut server = Server { child, work };
    let mut token = None;
    for _ in 0..60 {
        // up to ~15 s to start
        std::thread::sleep(Duration::from_millis(250));
        token = token_in(&String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()));
        if token.is_some() || !matches!(server.child.try_wait(), Ok(None)) {
            break;
        }
    }
    let Some(token) = token else {
        return Ok(json!({ "error": "Kimi Code's local server didn't start" }));
    };
    let (status, body) = get(port, "/api/v1/oauth/usage", &token)?;
    if !(200..300).contains(&status) {
        return Ok(json!({ "error": format!("couldn't ask Kimi Code (HTTP {status})") }));
    }
    let body: Value = serde_json::from_slice(&body)?;
    let data = body.get("data").cloned().unwrap_or(Value::Null);
    if data.get("kind").and_then(Value::as_str) == Some("error") {
        let msg = data.get("message").and_then(Value::as_str).unwrap_or("error");
        let low = msg.to_lowercase();
        if low.contains("login") || low.contains("token") {
            return Ok(json!({ "error": "not signed in — run: kimi login", "auth": true }));
        }
        return Ok(json!({ "error": msg.chars().take(200).collect::<String>() }));
    }
    let Some(usages) = find_usages(&data, 0) else {
        return Ok(json!({ "error": "Kimi Code returned no quota" }));
    };
    let keep: Map<String, Value> = usages
        .iter()
        .filter(|(_, v)| v.is_object())
        .map(|(k, v)| (k.clone(), json!({ "usedRatio": v.get("usedRatio"), "resetAt": v.get("resetAt") })))
        .collect();
    Ok(json!({ "usages": keep }))
}

pub fn main(args: &[String]) -> i32 {
    let dir = cache();
    let _ = std::fs::create_dir_all(&dir);
    let Ok(lock) = std::fs::File::create(dir.join(".kimi.lock")) else { return 1 };
    if lock.try_lock().is_err() {
        return 0; // another refresh is running
    }
    let kimi = which("kimi").or_else(|| which(&home().join(".local/bin/kimi").to_string_lossy()));
    let mut doc = match kimi {
        None => json!({ "error": "Kimi Code isn't installed" }),
        Some(k) => ask(&k).unwrap_or_else(|e| json!({ "error": format!("couldn't ask Kimi Code ({})", e.kind()) })),
    };
    doc["updated"] = json!(iso_now());
    let out = dir.join("kimi.json");
    if let Err(e) = write_atomic(&out, &(dumps(&doc) + "\n"), 0o600) {
        eprintln!("veloguard-kimi-usage: {}: {e}", out.display());
        return 1;
    }
    if args.iter().any(|a| a == "--print") {
        println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_is_the_servers_own_line() {
        assert_eq!(token_in("Kimi web\n   Token:   abc.DEF-1  (keep it)\n").as_deref(), Some("abc.DEF-1"));
        assert_eq!(token_in("Token:abc\nMy Token: x\n"), None);
    }

    #[test]
    fn the_quota_is_found_wherever_it_is_nested() {
        let v = json!({ "a": [{ "b": { "usages": { "limit5h": { "usedRatio": 0.25 } } } }], "usages": {} });
        assert!(find_usages(&v, 0).unwrap().contains_key("limit5h"));
        assert!(find_usages(&json!({ "usages": {} }), 0).is_none());
    }

    #[test]
    fn a_chunked_reply_is_put_back_together() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 1024];
            let n = s.read(&mut b).unwrap();
            s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{\"a\":\r\n3\r\n 1}\r\n0\r\n\r\n").unwrap();
            String::from_utf8_lossy(&b[..n]).into_owned()
        });
        assert_eq!(get(port, "/x", "tok").unwrap(), (200, b"{\"a\": 1}".to_vec()));
        assert!(t.join().unwrap().contains("Authorization: Bearer tok\r\n"));
        assert!(get(port, "/x", "a\r\nHost: evil").is_err());
    }
}
