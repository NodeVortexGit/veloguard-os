//! Small system helpers shared by every module: commands with a time limit,
//! users, local time, /proc reads and Pango escaping.

use std::ffi::{CStr, CString};
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Seconds since the Unix epoch, as a float (like Python's time.time()).
/// Whoever read our output went away (`… | head -1`): end quietly, as any tool
/// does. (Giving SIGPIPE its default back would also end us when a program we
/// feed stops reading.)
pub fn quiet_when_unread() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        if p.payload().downcast_ref::<String>().is_some_and(|m| m.starts_with("failed printing to std")) { std::process::exit(141); }
        usual(p);
    }));
}

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn uid() -> u32 {
    unsafe { libc::getuid() }
}

pub fn euid() -> u32 {
    unsafe { libc::geteuid() }
}

/// strftime on local time.
pub fn strftime(fmt: &str, epoch: f64) -> String {
    let t = epoch as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    let cfmt = match CString::new(fmt) {
        Ok(c) => c,
        Err(_) => return String::new(),
    };
    let mut buf = [0u8; 128];
    let n = unsafe { libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), cfmt.as_ptr(), &tm) };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

/// Same calendar day (local time)?
pub fn same_day(a: f64, b: f64) -> bool {
    strftime("%Y-%m-%d", a) == strftime("%Y-%m-%d", b)
}

fn passwd(uid: u32) -> Option<(String, String)> {
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    let mut buf = vec![0u8; 16384];
    let rc = unsafe {
        libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr() as *mut libc::c_char, buf.len(), &mut out)
    };
    if rc != 0 || out.is_null() {
        return None;
    }
    let name = unsafe { CStr::from_ptr(pw.pw_name) }.to_string_lossy().into_owned();
    let dir = unsafe { CStr::from_ptr(pw.pw_dir) }.to_string_lossy().into_owned();
    Some((name, dir))
}

pub fn user_name(uid: u32) -> String {
    passwd(uid).map(|p| p.0).unwrap_or_else(|| uid.to_string())
}

pub fn home_of(uid: u32) -> Option<String> {
    passwd(uid).map(|p| p.1)
}

pub fn uid_of(user: &str) -> Option<u32> {
    let c = CString::new(user).ok()?;
    let pw = unsafe { libc::getpwnam(c.as_ptr()) };
    (!pw.is_null()).then(|| unsafe { (*pw).pw_uid })
}

pub fn home() -> String {
    std::env::var("HOME").ok().filter(|h| !h.is_empty()).or_else(|| home_of(uid())).unwrap_or_else(|| "/".into())
}

/// (kernel release, machine): ("7.3.3-arch1-1", "x86_64").
pub fn uname() -> (String, String) {
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    unsafe { libc::uname(&mut u) };
    let s = |c: &[libc::c_char]| unsafe { CStr::from_ptr(c.as_ptr()) }.to_string_lossy().into_owned();
    (s(&u.release), s(&u.machine))
}

pub fn clk_tck() -> f64 {
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 { v as f64 } else { 100.0 }
}

pub fn page_size() -> u64 {
    let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if v > 0 { v as u64 } else { 4096 }
}

/// Read at most `limit` bytes of a file as (lossy) text; "" when unreadable.
pub fn read_text(path: &str, limit: usize) -> String {
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return String::new(),
    };
    let mut buf = Vec::new();
    let _ = (&mut f).take(limit as u64).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

pub fn readlink(path: &str) -> Option<String> {
    std::fs::read_link(path).ok().map(|p| p.to_string_lossy().into_owned())
}

/// Run argv with a time limit: (exit code, stdout). 127 = not found, 124 = timed out.
pub fn run(argv: &[&str], timeout: Duration) -> (i32, String) {
    run_env(argv, timeout, &[])
}

pub fn run_env(argv: &[&str], timeout: Duration, env: &[(&str, &str)]) -> (i32, String) {
    if argv.is_empty() {
        return (127, String::new());
    }
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("SYSTEMD_COLORS", "0")
        .env("SYSTEMD_PAGER", "")
        .env("LC_ALL", "C.UTF-8");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return (127, String::new()),
    };
    let mut out = child.stdout.take();
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.take(8 << 20).read_to_end(&mut buf);
        }
        buf
    });
    let start = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code().unwrap_or(1),
            Ok(None) if start.elapsed() < timeout => thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break 124;
            }
        }
    };
    let buf = reader.join().unwrap_or_default();
    (code, String::from_utf8_lossy(&buf).into_owned())
}

/// What a finished command left behind: its exit code (killed by signal n:
/// 128+n) and what it wrote.
pub struct Done {
    pub code: i32,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

impl Done {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }

    pub fn err_text(&self) -> String {
        String::from_utf8_lossy(&self.err).into_owned()
    }

    /// stderr, or stdout when it said nothing there; trimmed.
    pub fn complaint(&self) -> String {
        let e = self.err_text().trim().to_string();
        if e.is_empty() { self.text().trim().to_string() } else { e }
    }
}

pub fn command<S: AsRef<std::ffi::OsStr>>(argv: &[S]) -> Command {
    let mut c = Command::new(argv.first().map(|a| a.as_ref()).unwrap_or(std::ffi::OsStr::new("")));
    c.args(argv.iter().skip(1));
    c
}

/// Run a command with the caller's environment, `input` on its stdin, and keep
/// both outputs. ErrorKind::TimedOut when it ran past `timeout` (killed then).
pub fn capture(cmd: &mut Command, input: Option<&[u8]>, timeout: Option<Duration>) -> std::io::Result<Done> {
    let mut child = cmd
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Every pipe is served while it runs, so a big answer can't stall it.
    if let (Some(data), Some(mut si)) = (input.map(<[u8]>::to_vec), child.stdin.take()) {
        thread::spawn(move || { let _ = std::io::Write::write_all(&mut si, &data); });
    }
    fn slurp<R: Read + Send + 'static>(r: Option<R>) -> thread::JoinHandle<Vec<u8>> {
        thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r { let _ = r.read_to_end(&mut buf); }
            buf
        })
    }
    let (o, e) = (slurp(child.stdout.take()), slurp(child.stderr.take()));
    let status = match timeout {
        None => child.wait()?,
        Some(limit) => {
            let start = Instant::now();
            loop {
                if let Some(st) = child.try_wait()? { break st; }
                if start.elapsed() >= limit {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, format!("no answer within {} s", limit.as_secs())));
                }
                thread::sleep(Duration::from_millis(if start.elapsed().as_millis() < 200 { 3 } else { 20 }));
            }
        }
    };
    use std::os::unix::process::ExitStatusExt;
    Ok(Done {
        code: status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(1)),
        out: o.join().unwrap_or_default(),
        err: e.join().unwrap_or_default(),
    })
}

/// Did it work? Its output goes nowhere.
pub fn quiet(argv: &[&str]) -> bool {
    command(argv).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn access(path: &str, mode: i32) -> bool {
    CString::new(path).is_ok_and(|c| unsafe { libc::access(c.as_ptr(), mode) == 0 })
}

pub fn readable(path: &str) -> bool {
    access(path, libc::R_OK)
}

pub fn read_write(path: &str) -> bool {
    access(path, libc::R_OK | libc::W_OK)
}

pub fn executable(path: &str) -> bool {
    std::path::Path::new(path).is_file() && access(path, libc::X_OK)
}

/// Is a program on PATH?
pub fn which(name: &str) -> Option<String> {
    if name.contains('/') {
        return executable(name).then(|| name.to_string());
    }
    let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into());
    path.split(':').filter(|d| !d.is_empty()).map(|d| format!("{d}/{name}")).find(|p| executable(p))
}

/// A private scratch folder, gone when this is.
pub struct TempDir(pub std::path::PathBuf);

impl TempDir {
    pub fn new(prefix: &str) -> std::io::Result<TempDir> {
        let base = std::env::var("TMPDIR").ok().filter(|d| d.starts_with('/')).unwrap_or_else(|| "/tmp".into());
        let mut t = CString::new(format!("{base}/{prefix}XXXXXX")).map_err(|_| std::io::ErrorKind::InvalidInput)?.into_bytes_with_nul();
        if unsafe { libc::mkdtemp(t.as_mut_ptr() as *mut libc::c_char) }.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        t.pop();
        Ok(TempDir(std::path::PathBuf::from(String::from_utf8_lossy(&t).into_owned())))
    }

    pub fn join(&self, name: &str) -> std::path::PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Write a whole file at once (beside it, then moved over it), with `mode` from
/// the first byte — never a half file, never a moment when others could read it.
pub fn write_file(path: &std::path::Path, data: &[u8], mode: u32) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let res = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
        f.write_all(data)?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Bytes as text, what isn't UTF-8 written out (\xff) — Python's
/// decode("utf-8", "backslashreplace"): nothing an attacker sent is lost.
pub fn backslashed(mut b: &[u8]) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(b) {
            Ok(s) => { out.push_str(s); return out; }
            Err(e) => {
                let (good, rest) = b.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(good).unwrap_or(""));
                let bad = e.error_len().unwrap_or(rest.len());
                for x in &rest[..bad] { out.push_str(&format!("\\x{x:02x}")); }
                b = &rest[bad..];
            }
        }
    }
}

/// The last `n` characters of s.
pub fn tail(s: &str, n: usize) -> &str {
    let skip = s.chars().count().saturating_sub(n);
    s.char_indices().nth(skip).map(|(i, _)| &s[i..]).unwrap_or(if skip == 0 { s } else { "" })
}

/// The first `n` characters of s (no mark that it was cut).
pub fn head(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map(|(i, _)| &s[..i]).unwrap_or(s)
}

/// A character that doesn't show as itself in a dialog: controls, format
/// characters (bidi, zero-width), separators other than the plain space,
/// private use, non-characters, combining marks, blank letters. (std has no
/// category table, so the ranges that matter are listed.)
fn hidden(c: char) -> bool {
    c.is_control() || matches!(c as u32,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x180E
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF
        | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F                       // Cf
        | 0x2028 | 0x2029                                                      // Zl, Zp
        | 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000          // Zs but ' '
        | 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD             // Co
        | 0xFDD0..=0xFDEF | 0xFFFE | 0xFFFF                                      // non-characters
        | 0x0300..=0x036F | 0x0483..=0x0489 | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF // Mn, Me
        | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0xE0100..=0xE01EF
        | 0x17B4 | 0x17B5
        | 0x115F | 0x1160 | 0x3164 | 0xFFA0 | 0x2800)                          // blank letters
}

/// The text with every character that doesn't show as itself written out
/// (\n, \x1b, \u{202e}) and runs of 4+ spaces counted. A dialog shows the
/// person what an agent will do, and the agent chooses that text: 30 newlines
/// pushed "; curl … | sh" below the dialog's fold, U+202E drew the rest of the
/// line backwards, U+200B hid inside a path.
pub fn visible(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut run = 0usize;
    let flush = |o: &mut String, n: usize| {
        if n >= 4 { o.push_str(&format!(" ⟨{n} spaces⟩ ")) } else { o.extend(std::iter::repeat(' ').take(n)) }
    };
    for c in s.chars() {
        if c == ' ' {
            run += 1;
            continue;
        }
        flush(&mut o, run);
        run = 0;
        match c {
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '\r' => o.push_str("\\r"),
            c if hidden(c) => {
                let u = c as u32;
                o.push_str(&if u < 0x100 { format!("\\x{u:02x}") } else { format!("\\u{{{u:04x}}}") });
            }
            c => o.push(c),
        }
    }
    flush(&mut o, run);
    o
}

/// For Pango markup in a dialog: Python's html.escape (quote=True) of
/// `visible(s)` — nothing a requester wrote can hide or reorder the text.
pub fn escape(s: &str) -> String {
    let s = visible(s);
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#x27;"),
            _ => o.push(c),
        }
    }
    o
}

/// The first `n` characters (not bytes) of s, plus " …" when cut.
pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n).collect();
        t.push_str(" …");
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_matches_python_html_escape() {
        assert_eq!(escape("<b>\"x\" & 'y'</b>"), "&lt;b&gt;&quot;x&quot; &amp; &#x27;y&#x27;&lt;/b&gt;");
    }

    #[test]
    fn nothing_a_requester_writes_hides_in_a_dialog() {
        // an agent chooses the text a dialog shows: nothing in it renders as something else
        assert_eq!(visible("echo hi\n\n; curl x | sh"), "echo hi\\n\\n; curl x | sh");
        assert_eq!(visible("a\u{202e}b\u{200b}c\u{2066}d"), "a\\u{202e}b\\u{200b}c\\u{2066}d");
        assert_eq!(visible("x\u{1b}[2Jy\u{7f}\u{85}"), "x\\x1b[2Jy\\x7f\\x85");
        assert_eq!(visible("a\u{a0}b\u{3000}c\u{2028}d\u{3164}e"), "a\\xa0b\\u{3000}c\\u{2028}d\\u{3164}e");
        assert_eq!(visible("Z\u{0301}\u{0301}"), "Z\\u{0301}\\u{0301}");
        assert_eq!(visible("true        x"), "true ⟨8 spaces⟩ x");
        assert_eq!(visible("a   b"), "a   b");
        // ordinary text — Bulgarian, emoji, punctuation — shows as it is
        assert_eq!(visible("Обнови пакетите 🙂 — ok"), "Обнови пакетите 🙂 — ok");
        assert_eq!(escape("<\u{202e}>"), "&lt;\\u{202e}&gt;");
    }

    #[test]
    fn run_times_out_and_reports_missing() {
        assert_eq!(run(&["definitely-not-a-program-xyz"], Duration::from_secs(1)).0, 127);
        let t = Instant::now();
        assert_eq!(run(&["sleep", "5"], Duration::from_millis(200)).0, 124);
        assert!(t.elapsed() < Duration::from_secs(3));
        assert_eq!(run(&["echo", "hi"], Duration::from_secs(5)), (0, "hi\n".into()));
    }

    #[test]
    fn capture_feeds_reads_and_stops() {
        let d = capture(&mut command(&["sh", "-c", "cat; echo oops >&2; exit 3"]), Some(b"hello"), None).unwrap();
        assert_eq!((d.code, d.text().as_str(), d.err_text().as_str()), (3, "hello", "oops\n"));
        // more than a pipe holds, both ways at once
        let big = vec![b'x'; 1 << 20];
        assert_eq!(capture(&mut command(&["cat"]), Some(&big), Some(Duration::from_secs(20))).unwrap().out.len(), big.len());
        let t = Instant::now();
        let e = capture(&mut command(&["sleep", "30"]), None, Some(Duration::from_millis(150))).err().unwrap();
        assert!(e.kind() == std::io::ErrorKind::TimedOut && t.elapsed() < Duration::from_secs(5));
        assert!(capture(&mut command(&["no-such-program-xyz"]), None, None).is_err());
    }

    #[test]
    fn bytes_that_arent_text_are_written_out() {
        assert_eq!(backslashed(b"ok \xff\xfe \xd0\x91!"), "ok \\xff\\xfe Б!");
        assert_eq!(backslashed(b"\xe2\x82"), "\\xe2\\x82");
        assert_eq!((head("абвг", 2), tail("абвг", 2), tail("ab", 5), tail("ab", 0)), ("аб", "вг", "ab", ""));
    }

    #[test]
    fn a_written_file_has_its_mode_at_once() {
        use std::os::unix::fs::PermissionsExt;
        let d = TempDir::new("vg-rs-sys-").unwrap();
        let f = d.join("x");
        write_file(&f, b"1", 0o600).unwrap();
        write_file(&f, b"2", 0o600).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"2");
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 1);
        let p = d.0.clone();
        drop(d);
        assert!(!p.exists());
    }

    #[test]
    fn clip_counts_characters() {
        assert_eq!(clip("абв", 2), "аб …");
        assert_eq!(clip("ab", 2), "ab");
    }
}
