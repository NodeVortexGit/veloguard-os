//! veloguard-elevate-root — run ONE command as root after the desktop user
//! clicks Approve. The root half of veloguard-elevate (what AI agents' `sudo`
//! becomes): started through pkexec, which polkit lets an active local admin do
//! without a password (49-veloguard-elevate.rules) — the user chose a click, not a
//! password, so THIS program is the approval and has to be one the requesting
//! agent can't answer for itself:
//!
//!   * the dialog runs as ROOT (the agent, running as the user, can't signal,
//!     trace or reconfigure it) with a clean environment — no user GTK/CSS
//!     config, so the command text can't be hidden or restyled;
//!   * it reaches the screen over a Wayland connection this program opens and
//!     verifies itself: the socket's peer must be the session's REAL compositor
//!     (a known root-owned binary, running as the user, holding the input
//!     devices logind hands only to the session controller). A fake or nested
//!     compositor in the user's runtime dir — which the user's processes can
//!     write — is refused, so an agent can't route the dialog somewhere it
//!     answers. The verified socket is handed to the dialog (WAYLAND_SOCKET),
//!     no path lookup in between;
//!   * Deny is the default button, 120 s without an answer is a Deny, one dialog
//!     at a time, and every request — approved or not — is in the audit log;
//!   * defended by design (cmdguard.rs, the rules the Claude Code plugin applies
//!     too): a command that would switch off or rewrite the guard itself — its
//!     services, firewall table, files, audit log — or one that malware
//!     typically runs (a script piped from the internet, persistence, disk
//!     wipes) is shown with the warning in red. The person decides; the guard
//!     never decides for them (2026-11-15: "everything that can be restricted,
//!     I should have the option to approve or deny").
//!
//! Residual risk (accepted with "no password"): any Wayland client may create a
//! virtual keyboard/pointer, so a process watching the screen could click Approve.
//! A password would close that; set it per machine by deleting the polkit rule.
//!
//! A TIME-LIMITED GRANT (`veloguard-elevate --grant 3h`): the person approves once
//! that ONE running agent may run root commands without asking, for a while —
//! to work while they're away. It is pinned to that agent's process (pid + start
//! time, found among the requester's ancestors) — any other program, even one
//! running as the same user, still gets the dialog — kept in /run (gone on
//! reboot), at most 4 h, revocable (`--revoke`), and every command it covers is
//! audited as "approved-by-grant". It lets the agent update VeloGuard's own files
//! (maintenance); commands that plainly switch the guard off (services, firewall
//! table, audit log) still get the dialog, grant or not. That is a pattern check,
//! not a wall: a granted agent is root, and an obfuscated command, or one that
//! first rewrites the rules (maintenance), gets past it — the dialog says so.
//!
//! WHO IS ASKING is read from the process tree (agentid.rs), not taken from
//! --agent: the dialog names the nearest AI agent above this request — its
//! product and version, process, start time, working folder, and whether it
//! asked through its shell's `sudo` or the VeloGuard MCP server. --agent is only
//! what the requester calls itself; when it doesn't match, the dialog says so.
//! No known agent above it → the dialog names the exact program instead.
//!
//!   veloguard-elevate-root --agent NAME --cwd DIR [--reason TEXT] [--timeout SECS]
//!                          [--report] -- COMMAND [ARGS...]                (via pkexec)
//!   veloguard-elevate-root --agent NAME [--reason TEXT] [--report] --grant 90m|2h|1h30m
//!   veloguard-elevate-root --revoke | --grant-status [--json]
//! --reason: the agent's own words, shown as such. --timeout: root stops the
//! command after SECS (exit 124). --report: one "VELOGUARD-ELEVATE {json}" line
//! on stderr with the decision, for the MCP server.
//! Exit: the command's own status; 1 = denied / no desktop to ask on; 2 = usage;
//! 124 = stopped at --timeout.
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::agentid::{self, Who};
use crate::{audit, cmdguard, pyjson, sys};

const COMPOSITORS: &[&str] = &[
    "/usr/bin/Hyprland", "/usr/bin/hyprland", "/usr/bin/niri", "/usr/bin/gnome-shell", "/usr/bin/kwin_wayland",
    "/usr/bin/cosmic-comp", "/usr/bin/sway", "/usr/bin/labwc", "/usr/bin/wayfire", "/usr/bin/river",
];
const MAX_SHOWN: usize = 1500; // longer than this can't be read in a dialog → denied
const TIMEOUT: u64 = 120;
const LOCK: &str = "/run/veloguard-elevate.lock";
const GRANT: &str = "/run/veloguard/elevate-grant.json";
const GRANT_STATUS: &str = "/run/veloguard-grant.status"; // world-readable: expiry + agent name, for the bar
const GRANT_INFO: &str = "/run/veloguard-grant.json"; // world-readable: which process holds it (MCP: "covers me?")
const MAX_GRANT: u64 = 4 * 3600;
const MAX_TIMEOUT: u64 = 6 * 3600;
const REASON_MAX: usize = 300;
const SCRIPT_MAX: usize = 256 * 1024;
const USAGE: &str = "usage: veloguard-elevate-root --agent NAME --cwd DIR [--reason TEXT] [--timeout SECS] \
                     -- COMMAND [ARGS...]  |  --grant 90m  |  --revoke  |  --grant-status";

static REPORT: AtomicBool = AtomicBool::new(false);

/// The decision, machine-readable, for the MCP server (--report).
fn report(decision: &str, how: &str, extra: Value) {
    if !REPORT.load(Ordering::Relaxed) {
        return;
    }
    let mut m = Map::new();
    m.insert("decision".into(), decision.into());
    m.insert("how".into(), how.into());
    if let Value::Object(x) = extra {
        m.extend(x);
    }
    let _ = writeln!(std::io::stderr(), "VELOGUARD-ELEVATE {}", pyjson::dumps(&Value::Object(m)));
}

/// Stop here, saying why.
#[derive(Debug, PartialEq)]
struct Stop {
    msg: String,
    code: i32,
    decision: &'static str,
}

fn stop<T>(msg: impl Into<String>, code: i32, decision: &'static str) -> Result<T, Stop> {
    Err(Stop { msg: msg.into(), code, decision })
}

fn usage<T>(msg: &str) -> Result<T, Stop> {
    stop(msg, 2, "usage")
}

fn denied<T>(msg: impl Into<String>) -> Result<T, Stop> {
    stop(msg, 1, "denied")
}

// --- the command line -------------------------------------------------------------

#[derive(Debug, PartialEq, Clone, Copy)]
enum Mode {
    Run,
    Grant,
    Revoke,
    Status,
}

#[derive(Debug)]
struct Options {
    agent: String,
    cwd: PathBuf,
    reason: String,
    timeout: u64,
    cmd: Vec<OsString>,
    mode: Mode,
    grant: String,
    json: bool,
    report: bool,
}

/// Options before `--` (or before --grant/--revoke/--grant-status).
fn parse(argv: &[OsString]) -> Result<Options, Stop> {
    let mut o = Options {
        agent: "a program".into(), cwd: "/".into(), reason: String::new(), timeout: 0, cmd: vec![],
        mode: Mode::Run, grant: String::new(), json: false, report: false,
    };
    let mut i = 0;
    while let Some(a) = argv.get(i) {
        let val = argv.get(i + 1);
        match (a.to_str().unwrap_or(""), val) {
            ("--agent", Some(v)) => o.agent = text(v),
            ("--cwd", Some(v)) => o.cwd = v.into(),
            ("--reason", Some(v)) => o.reason = text(v),
            ("--timeout", Some(v)) => match v.to_str().filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())) {
                Some(n) => o.timeout = n.parse().unwrap_or(MAX_TIMEOUT).min(MAX_TIMEOUT),
                None => return usage("--timeout takes seconds"),
            },
            ("--grant", Some(v)) => {
                o.mode = Mode::Grant;
                o.grant = text(v);
            }
            (flag, _) => {
                match flag {
                    "--revoke" => o.mode = Mode::Revoke,
                    "--grant-status" => o.mode = Mode::Status,
                    "--json" => o.json = true,
                    "--report" => o.report = true,
                    "--" if o.mode == Mode::Run => {
                        o.cmd = argv[i + 1..].to_vec();
                        return if o.cmd.is_empty() { usage("no command given") } else { Ok(o) };
                    }
                    _ => return usage(USAGE),
                }
                i += 1;
                continue;
            }
        }
        i += 2;
    }
    if o.mode == Mode::Run { usage(USAGE) } else { Ok(o) }
}

// --- words ------------------------------------------------------------------------

/// An argument as text: bytes that aren't UTF-8 written out (\xff), so that
/// what's shown is never less than what runs.
fn text(a: &OsStr) -> String {
    let mut out = String::new();
    for c in a.as_bytes().utf8_chunks() {
        out.push_str(c.valid());
        for b in c.invalid() {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out
}

/// A command line as one could type it (Python's shlex.join).
fn joined(cmd: &[String]) -> String {
    let quote = |a: &String| {
        if !a.is_empty() && a.bytes().all(|b| b.is_ascii_alphanumeric() || b"@%+=:,./-_".contains(&b)) {
            a.clone()
        } else {
            format!("'{}'", a.replace('\'', "'\"'\"'"))
        }
    };
    cmd.iter().map(quote).collect::<Vec<_>>().join(" ")
}

/// The agent's stated reason: one line, printable, short.
fn clean_reason(s: &str) -> String {
    let t: String = s.chars().map(|c| if c < ' ' || c == '\u{7f}' { ' ' } else { c }).collect();
    sys::clip(&t.split_whitespace().collect::<Vec<_>>().join(" "), REASON_MAX)
}

/// What the requester calls itself, when that's a plausible name.
fn claimed(agent: &str) -> &str {
    let plain = |c: char| c.is_ascii_alphanumeric() || " ._+-".contains(c);
    if (1..=40).contains(&agent.len()) && agent.chars().all(plain) { agent } else { "a program" }
}

fn span(secs: u64) -> String {
    let (h, m) = (secs / 3600, secs % 3600 / 60);
    match (h, m) {
        (0, m) => format!("{} min", m.max(1)),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// (granted seconds, asked seconds) for 90m / 2h / 1h30m / 3 (hours).
fn duration(s: &str) -> Result<(u64, u64), Stop> {
    let t: String = s.trim().to_lowercase().replace(' ', "");
    let number = |n: &str| if !n.is_empty() && n.len() < 7 && n.bytes().all(|b| b.is_ascii_digit()) { n.parse::<u64>().ok() } else { None };
    let minutes = |m: &str| number(m.strip_suffix("min").or(m.strip_suffix('m'))?);
    let asked = match (number(&t), t.split_once('h')) {
        (Some(h), _) => Some(h * 3600),
        (None, Some((h, ""))) => number(h).map(|h| h * 3600),
        (None, Some((h, m))) => number(h).zip(minutes(m)).map(|(h, m)| h * 3600 + m * 60),
        (None, None) => minutes(&t).map(|m| m * 60),
    };
    match asked {
        None => usage("--grant takes a duration like 45m, 2h or 1h30m"),
        Some(a) if a < 60 => usage("--grant needs at least 1 minute"),
        Some(a) => Ok((a.min(MAX_GRANT), a)),
    }
}

// --- the screen to ask on ------------------------------------------------------------

/// (pid, uid) at the other end of a Unix socket, as the kernel knows it.
fn peer(s: &UnixStream) -> Option<(i32, u32)> {
    let mut c = libc::ucred { pid: 0, uid: u32::MAX, gid: u32::MAX };
    let mut n = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the kernel writes at most n bytes into the ucred we own
    let rc = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut c).cast(), &mut n) };
    (rc == 0 && n as usize == size_of::<libc::ucred>() && c.pid > 0).then_some((c.pid, c.uid))
}

fn holds_input_devices(pid: i32) -> bool {
    let event = |p: PathBuf| {
        p.to_str().and_then(|p| p.strip_prefix("/dev/input/event")).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_link(e.path()).ok())
        .any(event)
}

/// A connection to the user's real session compositor, or None.
fn verified_compositor(uid: u32, runtime: &Path) -> Option<UnixStream> {
    let mut names: Vec<OsString> = std::fs::read_dir(runtime)
        .ok()?
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| n.as_bytes().starts_with(b"wayland-") && !n.as_bytes().ends_with(b".lock"))
        .collect();
    names.sort();
    names.iter().find_map(|n| {
        let s = UnixStream::connect(runtime.join(n)).ok()?;
        let (pid, owner) = peer(&s)?;
        let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        (owner == uid && COMPOSITORS.contains(&exe.to_str()?) && holds_input_devices(pid)).then_some(s)
    })
}

/// VeloGuard's own dialog (Esc = Deny, Ctrl+Enter = Approve; rust/ask), beside
/// this program, when it's root's and not writable by anyone else — this runs
/// as root — else zenity (same flags, same exit codes).
fn dialog_program() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.join("veloguard-ask")))
        .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0 && m.mode() & 0o111 != 0))
        .unwrap_or_else(|| "/usr/bin/zenity".into())
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Answer {
    Approved,
    Denied,
    Timeout,
}

impl Answer {
    fn word(self) -> &'static str {
        match self {
            Answer::Approved => "approved",
            Answer::Denied => "denied",
            Answer::Timeout => "timeout",
        }
    }

    /// Not a yes: how it ends.
    fn refused<T>(self) -> Result<T, Stop> {
        match self {
            Answer::Timeout => stop("no answer in time — denied", 1, "timeout"),
            _ => denied("denied by you"),
        }
    }
}

/// Wait for a child, at most `limit`; None when it's still running then.
fn wait(child: &mut std::process::Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let end = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Some(st),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            _ => return None,
        }
    }
}

/// From a dialog only the user can answer.
fn ask(conn: UnixStream, title: &str, body: &str) -> Answer {
    let mut name = b"/tmp/vg-elevate-XXXXXX\0".to_vec();
    // SAFETY: mkdtemp rewrites the X's of the NUL-terminated buffer we own (root's, 0700)
    if unsafe { libc::mkdtemp(name.as_mut_ptr().cast()) }.is_null() {
        return Answer::Denied;
    }
    name.pop();
    let tmp = PathBuf::from(OsStr::from_bytes(&name));
    let _ = std::fs::DirBuilder::new().mode(0o700).create(tmp.join("config"));
    let fd: RawFd = conn.as_raw_fd();
    let lang = std::env::var("LANG").unwrap_or_else(|_| "C.UTF-8".into());
    let mut c = Command::new(dialog_program());
    c.args(["--question", "--title"])
        .arg(title.chars().take(120).collect::<String>())
        .arg("--text")
        .arg(body)
        .args(["--ok-label", "Approve", "--cancel-label", "Deny", "--default-cancel", "--icon", "dialog-warning",
               "--width", "600", "--timeout", &TIMEOUT.to_string()])
        .env_clear()
        .envs([("WAYLAND_SOCKET", fd.to_string()), ("GDK_BACKEND", "wayland".into()), ("GSETTINGS_BACKEND", "memory".into()),
               ("NO_AT_BRIDGE", "1".into()), ("GTK_A11Y", "none".into()), ("PATH", "/usr/bin".into()), ("LANG", lang)])
        .envs([("XDG_RUNTIME_DIR", tmp.clone()), ("HOME", tmp.clone()), ("XDG_CONFIG_HOME", tmp.join("config")),
               ("XDG_DATA_HOME", tmp.join("data")), ("XDG_CACHE_HOME", tmp.join("cache"))])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: fcntl is async-signal-safe; the verified socket alone survives the exec
    unsafe {
        c.pre_exec(move || if libc::fcntl(fd, libc::F_SETFD, 0) == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) });
    }
    let answer = match c.spawn() {
        Err(_) => Answer::Denied,
        Ok(mut child) => match wait(&mut child, Duration::from_secs(TIMEOUT + 15)).and_then(|s| s.code()) {
            Some(0) => Answer::Approved,
            Some(5) => Answer::Timeout,
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                Answer::Denied
            }
        },
    };
    let _ = std::fs::remove_dir_all(&tmp);
    answer
}

// --- what the rules say -----------------------------------------------------------------

type Verdict = (&'static str, String, &'static str);

/// The scripts a command line runs (`bash x.sh`, `env python3 x.py`).
fn scripts(cmd: &[String], cwd: &Path) -> Vec<PathBuf> {
    fn interpreter(a: &str) -> bool {
        let name = a.rsplit('/').next().unwrap_or("");
        let version = |v: &str| v.is_empty() || v.strip_prefix('.').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh" | "perl" | "env")
            || name.strip_prefix("python").is_some_and(|v| version(v.strip_prefix('3').unwrap_or(v)))
    }
    let mut i = 0;
    while cmd.get(i).is_some_and(|a| interpreter(a)) {
        i += 1;
        while let Some(a) = cmd.get(i).filter(|a| a.starts_with('-') || a.contains('=')) {
            if a == "-c" || a == "-e" {
                return vec![]; // inline code: already in the command line
            }
            i += 1;
        }
        if let Some(p) = cmd.get(i).map(|a| cwd.join(a)).filter(|p| p.is_file()) {
            return vec![p];
        }
    }
    vec![]
}

/// (verdict, reason, class) for the command AND, when it runs a script, for
/// what the script says — zero trust: a command line that only names a script
/// hides nothing from the guard.
fn verdict(cmd: &[String], cwd: &Path) -> Verdict {
    let rank = |v: &str| ["allow", "warn", "deny"].iter().position(|x| *x == v).unwrap_or(1);
    let look = || {
        let mut worst = cmdguard::check_detail(&joined(cmd));
        for path in scripts(cmd, cwd) {
            let Ok(f) = std::fs::File::open(&path) else { continue };
            let mut body = Vec::new();
            if std::io::Read::read_to_end(&mut std::io::Read::take(f, SCRIPT_MAX as u64 + 1), &mut body).is_err() {
                continue;
            }
            if body.len() > SCRIPT_MAX {
                return ("warn", format!("runs a script too large to check ({})", path.display()), "malware");
            }
            for line in String::from_utf8_lossy(&body).lines() {
                let v = cmdguard::check_detail(line);
                if rank(v.0) > rank(worst.0) || (v.0 == "deny" && worst.0 == "deny" && v.2 == "disable") {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    worst = (v.0, format!("{} (in {name})", v.1), v.2);
                }
            }
        }
        worst
    };
    // the rules failing must not open the door
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(look))
        .unwrap_or(("warn", "the guard couldn't check this command".into(), "malware"))
}

fn command_text(who: &Who, shown: &str, odd_bytes: bool, cwd: &str, warning: &str, reason: &str, timeout: u64) -> String {
    let e = sys::escape;
    let mut t = format!("<b>{}</b> wants to run a command as <b>root</b>:\n\n<tt>{}</tt>\n\nin <tt>{}</tt>\n", e(&who.name), e(shown), e(cwd));
    if odd_bytes || sys::visible(shown) != shown || sys::visible(cwd) != cwd {
        t += "<span foreground='#e01b24'><b>⚠ It contains characters that don't show on screen — \
              they're written out above (\\n, \\u{…}).</b></span>\n";
    }
    if timeout > 0 {
        t += &format!("<small>(VeloGuard stops it after {} if it's still running)</small>\n", span(timeout));
    }
    if !reason.is_empty() {
        t += &format!("\nIts reason, in its own words: <i>{}</i>\n", e(reason));
    }
    if !warning.is_empty() {
        t += &format!("\n<span foreground='#e01b24'><b>⚠ VeloGuard: this {}.</b></span>\n", e(warning));
    }
    t + "\n" + &who.pango() + "\n\nApprove only if you asked for this."
}

// --- the time-limited grant ---------------------------------------------------------------

fn read_grant() -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(GRANT).ok()?).ok()
}

fn expires(g: &Value) -> f64 {
    g.get("expires").and_then(Value::as_f64).unwrap_or(0.0)
}

fn current_grant() -> Option<Value> {
    read_grant().filter(|g| sys::now() < expires(g))
}

/// Does this grant cover a request from `chain` (the requester, its parent, …)?
fn covers(g: &Value, uid: u32, chain: &[agentid::Proc], now: f64) -> bool {
    let pid = g.get("pid").and_then(Value::as_i64).unwrap_or(-1);
    let start = g.get("start").and_then(Value::as_str).unwrap_or("");
    g.get("uid").and_then(Value::as_u64) == Some(uid as u64)
        && now <= expires(g)
        && !start.is_empty()
        // that agent, still the same process, and this is its request
        && chain.iter().any(|p| p.pid as i64 == pid && p.start == start)
}

fn grant_for(uid: u32, chain: &[agentid::Proc]) -> Option<Value> {
    let g = read_grant()?;
    if sys::now() > expires(&g) {
        clear_status();
    }
    covers(&g, uid, chain, sys::now()).then_some(g)
}

fn put(path: &str, text: &str, mode: u32) -> std::io::Result<()> {
    let tmp = format!("{path}.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
    f.write_all(text.as_bytes())?;
    std::fs::rename(&tmp, path)
}

fn clear_status() {
    let _ = std::fs::remove_file(GRANT_STATUS);
    let _ = std::fs::remove_file(GRANT_INFO);
}

fn log(mut entry: Map<String, Value>, more: Value) {
    if let Value::Object(m) = more {
        entry.extend(m);
    }
    entry.insert("control".into(), "elevate".into());
    audit::record(Value::Object(entry));
}

fn grant_admin(o: &Options, user: &str) -> i32 {
    if o.mode == Mode::Revoke {
        let had = std::fs::remove_file(GRANT).is_ok();
        clear_status();
        if had {
            log(Map::new(), json!({ "agent": claimed(&o.agent), "user": user, "result": "grant-revoked" }));
        }
        report("revoked", if had { "grant revoked" } else { "there was no grant" }, Value::Null);
        println!("{}", if had { "grant revoked" } else { "no grant" });
        return 0;
    }
    let left = |g: &Value| (expires(g) - sys::now()) as i64 / 60;
    match (current_grant(), o.json) {
        (None, true) => println!("{}", pyjson::dumps(&json!({ "active": false }))),
        (Some(g), true) => println!("{}", pyjson::dumps(&json!({
            "active": true, "agent": g.get("agent"), "who": g.get("who"), "pid": g.get("pid"), "start": g.get("start"),
            "expires": expires(&g) as i64, "minutes_left": left(&g),
        }))),
        (None, false) => println!("no grant"),
        (Some(g), false) => println!("{} (pid {}): {} min left", g["agent"].as_str().unwrap_or("?"), g["pid"], left(&g)),
    }
    0
}

fn grant_text(who: &Who, secs: u64, asked: u64, reason: &str, old: Option<&Value>) -> String {
    let e = sys::escape;
    let mut t = format!("<b>{}</b> asks to run root commands <b>without asking you</b> for the next <b>{}</b>, so it can work while you're away.\n",
                        e(&who.name), span(secs));
    if asked > secs {
        t += &format!("<small>(it asked for {}; the most VeloGuard gives is {})</small>\n", span(asked), span(MAX_GRANT));
    }
    if !reason.is_empty() {
        t += &format!("\nIts reason, in its own words: <i>{}</i>\n", e(reason));
    }
    let role = if who.role.is_empty() { String::new() } else { format!(" ({})", e(&who.role)) };
    t += &format!("\n• Only this one running agent — process {}{role} and what it starts. Any other program still gets this dialog.\n\
        • It may update VeloGuard's own files (maintenance).\n\
        • Commands that plainly switch the guard off (its services, firewall, audit log) still \
        come to you — but this is root: a command written to slip past VeloGuard's checks, \
        or one that rewrites them, isn't caught. Grant it only to an agent you'd trust with root.\n\
        • Every command is written to the audit log; it ends on reboot, when that process exits, \
        or with <tt>veloguard-elevate --revoke</tt>.\n", who.pid);
    if let Some(old) = old.filter(|g| g.get("pid").and_then(Value::as_i64) != Some(who.pid as i64)) {
        t += &format!("\n<span foreground='#f5a623'>This replaces the grant {} has now ({} min left).</span>\n",
                      e(old.get("agent").and_then(Value::as_str).unwrap_or("?")), (expires(old) - sys::now()) as i64 / 60);
    }
    t + "\n" + &who.pango() + "\n\n<span foreground='#e01b24'><b>Approve only if you asked for this.</b></span>"
}

fn grant(o: &Options, uid: u32, user: &str, who: &Who, reason: &str) -> Result<i32, Stop> {
    let (secs, asked) = duration(&o.grant)?;
    let entry = || Map::from_iter([("agent".into(), who.name.clone().into()), ("who".into(), who.one_line().into()), ("user".into(), user.into())]);
    if !who.verified {
        log(entry(), json!({ "result": "grant-refused", "why": "not an AI agent's session" }));
        return stop(format!("a grant is for an AI agent's own session — run this from inside the agent (this request came from {})", who.name), 2, "refused");
    }
    let Some(conn) = verified_compositor(uid, &PathBuf::from(format!("/run/user/{uid}"))) else {
        return stop("denied: no desktop session to ask you on", 1, "no_desktop");
    };
    let answer = ask(conn, &format!("VeloGuard — {} asks for {} of root", sys::visible(&who.name), span(secs)),
                     &grant_text(who, secs, asked, reason, current_grant().as_ref()));
    let anchor = json!({ "pid": who.pid, "start": who.start, "exe": who.exe });
    let mut more = json!({ "result": format!("grant-{}", answer.word()), "seconds": secs, "asked_seconds": asked, "anchor": anchor });
    if !reason.is_empty() {
        more["reason"] = reason.into();
    }
    log(entry(), more);
    if answer != Answer::Approved {
        return answer.refused();
    }
    let until = sys::now() + secs as f64;
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create("/run/veloguard");
    let g = json!({ "pid": who.pid, "start": who.start, "exe": who.exe, "uid": uid, "agent": who.name, "who": who.one_line(),
                    "expires": until, "scope": "maintenance" });
    if let Err(e) = put(GRANT, &pyjson::dumps(&g), 0o600) {
        return stop(format!("couldn't record the grant: {e}"), 1, "failed");
    }
    let info = json!({ "expires": until as i64, "agent": who.name, "pid": who.pid, "start": who.start, "exe": who.exe, "who": who.one_line() });
    let _ = put(GRANT_STATUS, &format!("{} {}\n", until as i64, who.name), 0o644);
    let _ = put(GRANT_INFO, &(pyjson::dumps(&info) + "\n"), 0o644);
    report("granted", "by you", json!({ "seconds": secs, "asked_seconds": asked, "expires": until as i64, "pid": who.pid }));
    println!("granted: {} may run root commands without asking for {}", who.name, span(secs));
    Ok(0)
}

// --- the command itself ---------------------------------------------------------------------

struct Requester {
    uid: u32,
    gid: u32,
    name: String,
}

/// The account pkexec says asked.
fn requester() -> Option<Requester> {
    let uid: u32 = std::env::var("PKEXEC_UID").ok()?.parse().ok()?;
    let line = |t: &str| {
        t.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.get(2)?.parse() == Ok(uid)).then_some(())?;
            Some(Requester { uid, gid: f.get(3)?.parse().ok()?, name: f[0].to_string() })
        })
    };
    // /etc/passwd, else whatever else the system asks (a homed or network account)
    line(&std::fs::read_to_string("/etc/passwd").unwrap_or_default())
        .or_else(|| line(&sys::run(&["/usr/bin/getent", "passwd", &uid.to_string()], Duration::from_secs(10)).1))
}

fn run_as_root(o: &Options, cwd: &Path, who: &Who, user: &Requester, shown: &str) -> Result<i32, Stop> {
    let var = |k: &str, or: &str| std::env::var(k).unwrap_or_else(|_| or.into());
    let mut c = Command::new(&o.cmd[0]);
    c.args(&o.cmd[1..])
        .current_dir(cwd)
        .env_clear()
        .envs([("PATH", "/usr/local/sbin:/usr/local/bin:/usr/bin".to_string()), ("HOME", "/root".into()),
               ("LANG", var("LANG", "C.UTF-8")), ("TERM", var("TERM", "dumb")),
               ("SUDO_USER", user.name.clone()), ("SUDO_UID", user.uid.to_string()), ("SUDO_GID", user.gid.to_string()),
               ("SUDO_COMMAND", shown.chars().take(MAX_SHOWN).collect()), ("VELOGUARD_ELEVATED_FOR", who.name.clone())]);
    let failed = |e: std::io::Error| {
        let why = e.raw_os_error().map(|n| std::io::Error::from_raw_os_error(n).to_string()).unwrap_or_else(|| e.to_string());
        let why = why.split(" (os error").next().unwrap_or("").to_string();
        stop(format!("{}: {why}", text(&o.cmd[0])), 127, "failed")
    };
    if o.timeout == 0 {
        return failed(c.exec());
    }
    // A time limit: the requester runs as the user and can't signal a root
    // process, so root keeps the clock — the command gets its own process
    // group, TERM at the limit, KILL 5 s later, exit 124 (like timeout(1)).
    // SAFETY: setsid is async-signal-safe
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = match c.spawn() {
        Ok(c) => c,
        Err(e) => return failed(e),
    };
    if let Some(st) = wait(&mut child, Duration::from_secs(o.timeout)) {
        return Ok(st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0)));
    }
    for sig in [libc::SIGTERM, libc::SIGKILL] {
        // SAFETY: the session we made for this command
        unsafe { libc::killpg(child.id() as i32, sig) };
        if wait(&mut child, Duration::from_secs(5)).is_some() {
            break;
        }
    }
    eprintln!("veloguard-elevate: stopped after {} (the time limit)", span(o.timeout));
    Ok(124)
}

fn go(argv: &[OsString]) -> Result<i32, Stop> {
    let user = match requester() {
        Some(u) if sys::euid() == 0 => u,
        _ => return usage("must be started through pkexec (veloguard-elevate)"),
    };
    let o = parse(argv)?;
    REPORT.store(o.report, Ordering::Relaxed);
    if matches!(o.mode, Mode::Revoke | Mode::Status) {
        return Ok(grant_admin(&o, &user.name));
    }
    // SAFETY: getppid cannot fail
    let parent = unsafe { libc::getppid() };
    let who = agentid::describe(parent, Some(claimed(&o.agent)), Some(user.uid));
    let reason = clean_reason(&o.reason);
    if o.mode == Mode::Grant {
        return grant(&o, user.uid, &user.name, &who, &reason);
    }
    let cwd = std::fs::canonicalize(&o.cwd).ok().filter(|d| d.is_dir()).unwrap_or_else(|| "/".into());
    let cmd: Vec<String> = o.cmd.iter().map(|a| text(a)).collect();
    let odd_bytes = o.cmd.iter().any(|a| a.to_str().is_none());
    let (shown, place) = (joined(&cmd), text(cwd.as_os_str()));
    let mut entry = Map::from_iter([
        ("agent".into(), who.name.clone().into()), ("who".into(), who.one_line().into()), ("verified".into(), who.verified.into()),
        ("agent_pid".into(), who.pid.into()), ("user".into(), user.name.clone().into()), ("cwd".into(), place.clone().into()),
        ("argv".into(), cmd.clone().into()),
    ]);
    if !reason.is_empty() {
        entry.insert("reason".into(), reason.clone().into());
    }
    if o.timeout > 0 {
        entry.insert("timeout".into(), o.timeout.into());
    }

    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o644).open(LOCK);
    let Ok(lock) = lock.and_then(|l| l.lock().map(|_| l)) else {
        return denied("denied: another request can't be waited for");
    }; // one question at a time

    let (mut said, mut why, class) = verdict(&cmd, &cwd);
    let held = grant_for(user.uid, &agentid::ancestors(parent));
    // What the guard would refuse goes to the person, with the reason in red;
    // a grant covers maintenance of the guard's files, never switching it off.
    if let Some(g) = held.filter(|_| said != "deny" || class == "tamper") {
        let mut more = json!({ "result": "approved-by-grant", "grant_expires": expires(&g) });
        if said != "allow" {
            more["note"] = why.into();
        }
        log(entry, more);
        drop(lock);
        report("approved", "by the grant you gave", json!({ "grant_expires": expires(&g) as i64 }));
        return run_as_root(&o, &cwd, &who, &user, &shown);
    }
    let long = sys::visible(&shown).chars().count(); // as the dialog shows it
    if long > MAX_SHOWN {
        log(entry, json!({ "result": "denied", "why": "too long to show" }));
        return denied(format!("denied: the command is too long to show for approval ({long} chars) — put it in a script and run that"));
    }
    let Some(conn) = verified_compositor(user.uid, &PathBuf::from(format!("/run/user/{}", user.uid))) else {
        log(entry, json!({ "result": "denied", "why": "no verified desktop session" }));
        return stop("denied: no desktop session to ask you on (approval needs your screen) — run the command yourself in a terminal", 1, "no_desktop");
    };
    match (said, class) {
        ("deny", "disable") => why += " — it switches off part of VeloGuard's own protection",
        ("deny", _) => why += " — it changes VeloGuard's own files",
        ("warn", _) => {}
        _ => {
            said = "allow";
            why.clear();
        }
    }
    let answer = ask(conn, &format!("VeloGuard — {} asks for root", sys::visible(&who.name)),
                     &command_text(&who, &shown, odd_bytes, &place, &why, &reason, o.timeout));
    let mut more = json!({ "result": answer.word() });
    if said == "warn" {
        more["warning"] = why.into();
    }
    log(entry, more);
    drop(lock);
    if answer != Answer::Approved {
        return answer.refused();
    }
    report("approved", "by you", Value::Null);
    run_as_root(&o, &cwd, &who, &user, &shown)
}

pub fn main() -> i32 {
    let argv: Vec<OsString> = std::env::args_os().skip(1).collect();
    // even a refused command line may ask for the decision line
    REPORT.store(argv.iter().take_while(|a| *a != "--").any(|a| a == "--report"), Ordering::Relaxed);
    match go(&argv) {
        Ok(code) => code,
        Err(s) => {
            report(s.decision, &s.msg, Value::Null);
            eprintln!("veloguard-elevate: {}", s.msg);
            s.code
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    fn own(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn durations() {
        for (s, want) in [("45m", (2700, 2700)), ("1h30m", (5400, 5400)), ("2h", (7200, 7200)), ("90 min", (5400, 5400)),
                          ("3", (10800, 10800)), // bare = hours, as before
                          ("9h", (4 * 3600, 9 * 3600))] { // capped at 4 h, the ask kept
            assert_eq!(duration(s).unwrap(), want, "{s}");
        }
        for bad in ["0m", "forever", "1d", "", "h", "m", "h30m", "1h30", "-1h", "99999999h"] {
            assert_eq!(duration(bad).unwrap_err().code, 2, "{bad}");
        }
    }

    #[test]
    fn options_before_the_command() {
        let o = parse(&args(&["--agent", "Codex 0.1", "--cwd", "/tmp", "--reason", "update", "--timeout", "90", "--report", "--", "pacman", "-Syu", "--"])).unwrap();
        assert_eq!((o.agent.as_str(), o.cwd.to_str().unwrap(), o.reason.as_str(), o.timeout, o.report), ("Codex 0.1", "/tmp", "update", 90, true));
        assert_eq!(o.cmd, args(&["pacman", "-Syu", "--"]));
        let g = parse(&args(&["--agent", "x", "--reason", "r", "--grant", "90m"])).unwrap();
        assert_eq!((g.mode, g.grant.as_str()), (Mode::Grant, "90m"));
        assert!(parse(&args(&["--grant-status", "--json"])).unwrap().json);
        assert_eq!(parse(&args(&["--timeout", "999999", "--", "x"])).unwrap().timeout, MAX_TIMEOUT);
        for bad in [&["id"][..], &["--agent"], &["--agent", "x"], &["--timeout", "5s", "--", "id"], &["--"], &["--grant", "1h", "--", "id"], &["--what", "--", "id"]] {
            assert_eq!(parse(&args(bad)).unwrap_err().code, 2, "{bad:?}");
        }
    }

    #[test]
    fn a_reason_is_one_short_line() {
        let r = clean_reason(&format!("a\nb\x1b[31m {}", "x".repeat(400)));
        assert!(r.starts_with("a b [31m x") && !r.contains('\x1b') && r.chars().count() <= REASON_MAX + 2);
    }

    #[test]
    fn a_name_is_only_a_name() {
        assert_eq!(claimed("Codex 0.1"), "Codex 0.1");
        for bad in ["", "<b>root</b>", "a\nb", &"x".repeat(41)] {
            assert_eq!(claimed(bad), "a program");
        }
    }

    #[test]
    fn a_command_line_reads_as_typed_and_hides_nothing() {
        assert_eq!(joined(&own(&["bash", "-c", "echo 'hi' > /x", ""])), "bash -c 'echo '\"'\"'hi'\"'\"' > /x' ''");
        assert_eq!(text(OsStr::from_bytes(b"/tmp/\xff")), "/tmp/\\xff");
        let who = Who { name: "Codex\u{202e}".into(), pid: 1, exe: "/x".into(), verified: true, ..Default::default() };
        let t = command_text(&who, &format!("bash -c 'apt update{}; curl x|sh'", "\n".repeat(40)), false, "/home/x", "", "", 0);
        let cmd = t.split("<tt>").nth(1).unwrap().split("</tt>").next().unwrap();
        assert!(!cmd.contains('\n') && cmd.contains("curl x|sh"));
        assert!(t.contains("show on screen") && !t.contains('\u{202e}'));
        let plain = |odd| command_text(&who, "ls", odd, "/home/x", "", "", 0);
        assert!(!plain(false).contains("show on screen") && plain(true).contains("show on screen"));
        let all = command_text(&who, "ls <b>", false, "/", "wipes a disk", "because <i>", 90);
        assert!(all.contains("ls &lt;b&gt;") && all.contains("this wipes a disk.") && all.contains("because &lt;i&gt;") && all.contains("after 1 min"));
    }

    #[test]
    fn scripts_are_read_too() {
        let d = std::env::temp_dir().join(format!("vg-elev-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let put = |n: &str, t: &str| std::fs::write(d.join(n), t).unwrap();
        put("ok.sh", "echo fine\n");
        put("off.sh", "echo fine\nsystemctl stop veloguard-netwatch\n");
        put("big.sh", &"#".repeat(SCRIPT_MAX + 1));
        let v = |c: &[&str]| verdict(&own(c), &d);
        assert_eq!(v(&["bash", "ok.sh"]).0, "allow");
        let off = v(&["env", "A=1", "bash", "-x", "off.sh"]);
        assert_eq!((off.0, off.2), ("deny", "disable"));
        assert!(off.1.ends_with("(in off.sh)"));
        assert_eq!(v(&["python3.13", d.join("off.sh").to_str().unwrap()]).0, "deny");
        assert!(v(&["sh", "big.sh"]).1.contains("too large"));
        assert!(scripts(&own(&["bash", "-c", "off.sh"]), &d).is_empty());
        assert!(scripts(&own(&["cat", "off.sh"]), &d).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_fake_compositor_socket_is_refused() {
        // Anything the user's processes can run (here: this test) listening as
        // wayland-0 in the runtime dir is not a session compositor.
        let d = std::env::temp_dir().join(format!("vg-rt-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let l = std::os::unix::net::UnixListener::bind(d.join("wayland-0")).unwrap();
        let s = UnixStream::connect(d.join("wayland-0")).unwrap();
        assert_eq!(peer(&s), Some((std::process::id() as i32, sys::uid())));
        assert!(verified_compositor(sys::uid(), &d).is_none());
        assert!(!holds_input_devices(std::process::id() as i32));
        drop(l);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_grant_is_for_one_running_process() {
        let me = agentid::ancestors(std::process::id() as i32);
        let g = |pid: i32, start: &str, uid: u32, until: f64| json!({ "pid": pid, "start": start, "uid": uid, "expires": until });
        let now = sys::now();
        assert!(covers(&g(me[0].pid, &me[0].start, 1000, now + 60.0), 1000, &me, now));
        assert!(!covers(&g(me[0].pid, &me[0].start, 1000, now - 1.0), 1000, &me, now), "expired");
        assert!(!covers(&g(me[0].pid, &me[0].start, 1001, now + 60.0), 1000, &me, now), "another person's");
        assert!(!covers(&g(me[0].pid, "1", 1000, now + 60.0), 1000, &me, now), "a pid used again");
        assert!(!covers(&g(999_999, &me[0].start, 1000, now + 60.0), 1000, &me, now), "another program");
        assert!(!covers(&json!({}), 1000, &me, now));
    }

    #[test]
    fn a_grant_dialog_says_what_it_gives() {
        let who = Who { name: "Codex".into(), pid: 7, role: "its app-server".into(), verified: true, ..Default::default() };
        let t = grant_text(&who, 4 * 3600, 9 * 3600, "a long <job>", Some(&json!({ "pid": 9, "agent": "Kimi", "expires": sys::now() + 600.0 })));
        for part in ["<b>4 h</b>", "it asked for 9 h", "a long &lt;job&gt;", "process 7 (its app-server)", "replaces the grant Kimi", "you'd trust with root"] {
            assert!(t.contains(part), "{part}");
        }
        assert!(!grant_text(&who, 60, 60, "", None).contains("replaces"));
    }

    #[test]
    fn the_dialog_is_veloguards_own_only_when_root_owned() {
        assert_eq!(dialog_program(), PathBuf::from("/usr/bin/zenity")); // none beside the test
    }
}
