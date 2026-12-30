//! HTTP(S) for the guard, by curl — on every Arch system (pacman needs it),
//! with the system's certificates and proxy settings. The request goes to it on
//! stdin, never as arguments: an API key on a command line is readable by every
//! user of the machine.

use crate::sys;
use std::path::Path;
use std::time::Duration;

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// One line of a curl config: the value in quotes, escaped its way.
fn line(key: &str, value: &str) -> String {
    let mut v = String::with_capacity(value.len() + 2);
    for c in value.chars() {
        match c {
            '\\' => v.push_str("\\\\"),
            '"' => v.push_str("\\\""),
            '\n' => v.push_str("\\n"),
            '\r' => v.push_str("\\r"),
            '\t' => v.push_str("\\t"),
            c => v.push(c),
        }
    }
    format!("{key} = \"{v}\"\n")
}

fn curl(config: String, limit: Option<Duration>) -> Result<Vec<u8>, String> {
    let d = sys::capture(&mut sys::command(&["curl", "-q", "--config", "-"]), Some(config.as_bytes()), limit)
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "curl is missing".to_string() } else { e.to_string() })?;
    if d.ok() {
        return Ok(d.out);
    }
    let said = d.err_text();
    let said = said.lines().rev().find(|l| l.contains("curl: (")).unwrap_or(said.trim());
    Err(said.split_once(") ").filter(|_| said.starts_with("curl: (")).map(|(_, m)| m).unwrap_or(said).trim().to_string())
}

fn base(url: &str) -> Result<String, String> {
    let proto = if url.starts_with("https://") { "=https" } else if url.starts_with("http://") { "=http,https" } else {
        return Err(format!("not a web address: {url}"));
    };
    if url.chars().any(|c| c.is_control() || c == ' ') {
        return Err("a control character or a space in the web address".into());
    }
    Ok(format!("silent\nshow-error\ngloboff\n{}{}{}{}", line("url", url), line("proto", proto),
               line("noproxy", &format!("127.0.0.1,localhost,::1{}", std::env::var("NO_PROXY").or_else(|_| std::env::var("no_proxy"))
                    .map(|n| format!(",{n}")).unwrap_or_default())),
               line("user-agent", "veloguard")))
}

/// One request; Ok whatever the status, Err when there's no answer (and why).
pub fn request(url: &str, headers: &[(&str, &str)], body: Option<&str>, seconds: u64) -> Result<Response, String> {
    let mut c = base(url)?;
    for (k, v) in headers {
        if v.chars().any(char::is_control) {
            return Err(format!("a control character in the {k} header"));
        }
        c += &line("header", &format!("{k}: {v}"));
    }
    if let Some(b) = body {
        c += &line("data-raw", b);
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
            c += &line("header", "content-type: application/json");
        }
    }
    c += &format!("max-time = {seconds}\n{}", line("write-out", "\n%{http_code}"));
    let out = curl(c, Some(Duration::from_secs(seconds + 5)))?;
    let cut = out.iter().rposition(|b| *b == b'\n').ok_or("no answer")?;
    let status = std::str::from_utf8(&out[cut + 1..]).ok().and_then(|s| s.trim().parse().ok()).ok_or("no answer")?;
    Ok(Response { status, body: out[..cut].to_vec() })
}

/// Fetch a file whole (following redirects, https stays https); an error status
/// is an error. No total limit — a kernel is 150 MB — but a stalled one stops.
pub fn download(url: &str, dest: &Path) -> Result<(), String> {
    let mut c = base(url)?;
    c += "location\nfail\nconnect-timeout = 30\nspeed-limit = 1\nspeed-time = 30\nmax-redirs = 10\n";
    c += &line("proto-redir", if url.starts_with("https://") { "=https" } else { "=http,https" });
    c += &line("output", &dest.to_string_lossy());
    curl(c, None).map(|_| ())
}

/// A small file's bytes: from the web, or from a path.
pub fn fetch(src: &str) -> Result<Vec<u8>, String> {
    if !src.starts_with("http://") && !src.starts_with("https://") {
        return std::fs::read(src).map_err(|e| format!("{src}: {e}"));
    }
    let d = sys::TempDir::new("vg-fetch-").map_err(|e| e.to_string())?;
    let f = d.join("file");
    download(src, &f)?;
    std::fs::read(&f).map_err(|e| format!("{src}: {e}"))
}

/// Percent-encode everything but letters, digits and _.-~ (one path segment).
pub fn quote(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"_.-~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// A web server for one test: gives each answer in turn, keeps the requests.
    pub fn serve(answers: Vec<(u16, &'static str)>) -> (String, std::sync::mpsc::Receiver<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (code, body) in answers {
                let (mut s, _) = l.accept().unwrap();
                let mut got = Vec::new();
                let mut buf = [0u8; 65536];
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).into_owned();
                    let Some((head, rest)) = text.split_once("\r\n\r\n") else { if n == 0 { break } else { continue } };
                    let len: usize = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                        .unwrap_or(0);
                    if rest.len() >= len || n == 0 { break; }
                }
                let _ = tx.send(String::from_utf8_lossy(&got).into_owned());
                let _ = write!(s, "HTTP/1.1 {code} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            }
        });
        (url, rx)
    }

    #[test]
    fn a_request_and_its_answer() {
        let (url, rx) = serve(vec![(200, "{\"a\":\n1}"), (404, "nope")]);
        let body = "{\"q\":\"a \\\"quote\\\", a \\\\ and Бг\\n\"}";
        let r = request(&format!("{url}/x"), &[("x-api-key", "s3cret\"\\")], Some(body), 10).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, b"{\"a\":\n1}".as_slice()));
        let sent = rx.recv().unwrap();
        assert!(sent.starts_with("POST /x HTTP/1.1") && sent.contains("x-api-key: s3cret\"\\\r\n") && sent.ends_with(body), "{sent}");
        let r = request(&url, &[], None, 10).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (404, b"nope".as_slice()));
        assert!(rx.recv().unwrap().starts_with("GET / "));
        assert!(request("http://127.0.0.1:9/", &[], None, 5).is_err());
        assert!(request("file:///etc/passwd", &[], None, 5).is_err());
        assert!(request("http://127.0.0.1:9/", &[("a", "b\r\nc: d")], None, 5).is_err());
    }

    #[test]
    fn files_from_the_web_or_a_path() {
        let (url, _rx) = serve(vec![(200, "data"), (500, "broken")]);
        assert_eq!(fetch(&url).unwrap(), b"data");
        assert!(fetch(&url).is_err());
        assert!(fetch("/no/such/file").is_err());
        assert_eq!(quote("a/b c:é"), "a%2Fb%20c%3A%C3%A9");
    }
}
