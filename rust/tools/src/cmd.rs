//! Running the system's own programs the way the shell scripts did: quietly,
//! for their output, as root, detached — and the few things every VeloGuard
//! tool says and asks (a tagged line, a notification, a menu).
use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, ExitStatus, Stdio};
use std::time::Duration;

use crate::util;

fn command<S: AsRef<OsStr>>(argv: &[S]) -> Command {
    let mut c = Command::new(argv[0].as_ref());
    c.args(&argv[1..]);
    c
}

/// As a shell's $?: 127 when it isn't there, 126 when it can't be run, 128 + the signal that ended it.
fn code(r: std::io::Result<ExitStatus>) -> i32 {
    match r {
        Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 127,
        Err(_) => 126,
    }
}

/// `argv…`, on our own terminal; its exit code. A missing program is named there, as a shell does.
pub fn run<S: AsRef<OsStr>>(argv: &[S]) -> i32 {
    let r = command(argv).status();
    if let Err(e) = &r { complain(argv[0].as_ref(), e) }
    code(r)
}

fn complain(program: &OsStr, e: &std::io::Error) {
    let why = if e.kind() == std::io::ErrorKind::NotFound { "command not found".into() } else { e.to_string() };
    eprintln!("{}: {why}", program.to_string_lossy());
}

/// A package operation (its exit code), when it's its turn: pacman gives up at once while another
/// one holds its database, and on the first boot several of ours start together.
/// (A lock without a running pacman is left from a killed one; pacman says what to do.)
pub fn pacman(operation: impl Fn() -> i32) -> i32 {
    let busy = || std::path::Path::new("/var/lib/pacman/db.lck").exists() && ok(&["pgrep", "-x", "pacman"]);
    let mut told = false;
    loop {
        while busy() {
            if !told { eprintln!("waiting for another package operation to finish…") }
            told = true;
            std::thread::sleep(Duration::from_secs(2));
        }
        let code = operation();
        if code == 0 || !busy() { return code }
    }
}

/// `argv… >/dev/null 2>&1`: did it succeed?
pub fn ok<S: AsRef<OsStr>>(argv: &[S]) -> bool { code(command(argv).stdout(Stdio::null()).stderr(Stdio::null()).status()) == 0 }

/// `$(argv… 2>/dev/null)` and its exit code; the last newlines go, as in a shell.
pub fn get<S: AsRef<OsStr>>(argv: &[S]) -> (i32, String) {
    match command(argv).stderr(Stdio::null()).stdin(Stdio::inherit()).output() {
        Ok(o) => (code(Ok(o.status)), text(&o.stdout)),
        e => (code(e.map(|o| o.status)), String::new()),
    }
}

/// `$(argv… 2>/dev/null)`, whatever its exit code.
pub fn out<S: AsRef<OsStr>>(argv: &[S]) -> String { get(argv).1 }

/// `$(argv… 2>&1)` and its exit code (standard output first, then errors).
pub fn both<S: AsRef<OsStr>>(argv: &[S]) -> (i32, String) {
    match command(argv).stdin(Stdio::inherit()).output() {
        Ok(o) => {
            let all = [o.stdout, o.stderr].concat();
            (code(Ok(o.status)), text(&all))
        }
        e => (code(e.map(|o| o.status)), String::new()),
    }
}

/// `argv…` with this on its standard input: its exit code and output (errors stay on our terminal).
pub fn feed<S: AsRef<OsStr>>(argv: &[S], input: &[u8]) -> (i32, String) {
    let mut child = match command(argv).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => return (code(Err(e)), String::new()),
    };
    let (mut pipe, input) = (child.stdin.take(), input.to_vec());
    let writer = std::thread::spawn(move || {
        // a menu closed before it read the whole list is no reason to die of SIGPIPE (main puts its default back)
        // SAFETY: a zeroed set, emptied, then masked for this thread alone
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGPIPE);
            libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        }
        if let Some(p) = pipe.as_mut() { let _ = p.write_all(&input); }
    });
    let r = child.wait_with_output();
    let _ = writer.join();
    match r {
        Ok(o) => (code(Ok(o.status)), text(&o.stdout)),
        Err(_) => (126, String::new()),
    }
}

fn text(b: &[u8]) -> String { String::from_utf8_lossy(b).trim_end_matches('\n').to_string() }

/// `setsid -f argv… </dev/null >/dev/null 2>&1`: on its own, it outlives us.
pub fn detached<S: AsRef<OsStr>>(argv: &[S]) -> bool {
    let mut c = command(argv);
    util::own_session(&mut c).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok()
}

/// `exec argv…`: the program takes our place. Comes back only when it can't, with a shell's code for it.
pub fn exec<S: AsRef<OsStr>>(argv: &[S]) -> i32 {
    let e = command(argv).exec();
    complain(argv[0].as_ref(), &e);
    code(Err(e))
}

pub fn have(program: &str) -> bool { util::which(program).is_some() }

/// The environment variable, when it's set and not empty.
pub fn env(name: &str) -> Option<String> { std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()).filter(|v| !v.is_empty()) }

pub fn env_or(name: &str, otherwise: &str) -> String { env(name).unwrap_or_else(|| otherwise.into()) }

/// `exec > >(tee -a LOG) 2>&1`: what we and our programs print goes to LOG too.
pub fn log_to(log: &str) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut tee = Command::new("tee").args(["-a", log]).stdin(Stdio::piped()).spawn()?;
    if let Some(pipe) = tee.stdin.take() {
        for fd in [1, 2] {
            // SAFETY: both are open descriptors of ours; tee ends when the last one closes
            if unsafe { libc::dup2(pipe.as_raw_fd(), fd) } < 0 { return Err(std::io::Error::last_os_error()); }
        }
    }
    Ok(())
}

// SAFETY: geteuid can't fail and touches nothing
pub fn is_root() -> bool { unsafe { libc::geteuid() == 0 } }

/// `argv…`, through sudo unless we're root already.
pub fn as_root<'a>(argv: &[&'a str]) -> Vec<&'a str> { if is_root() { argv.to_vec() } else { [&["sudo"], argv].concat() } }

/// `[name] line` in cyan on standard output, in yellow on standard error.
pub fn say(name: &str, line: &str) { println!("\x1b[1;36m[{name}]\x1b[0m {line}"); }
pub fn warn(name: &str, line: &str) { eprintln!("\x1b[1;33m[{name}]\x1b[0m {line}"); }

/// A quiet VeloGuard notification; false when there's nothing to show it with.
pub fn notify(title: &str, body: &str) -> bool { ok(&["notify-send", "-a", "VeloGuard", "-u", "low", title, body]) }

pub fn graphical() -> bool { env("WAYLAND_DISPLAY").is_some() || env("DISPLAY").is_some() }

/// The desktop's menu (veloguard-dmenu) over these rows; None when nothing was picked.
pub fn menu(prompt: &str, rows: &[String], width: u32, height: u32) -> Option<String> {
    let (w, h) = (width.to_string(), height.to_string());
    let list: String = rows.iter().flat_map(|r| [r.as_str(), "\n"]).collect();
    let (rc, picked) = feed(&["veloguard-dmenu", "-p", prompt, "--width", &w, "--height", &h], list.as_bytes());
    (rc == 0).then_some(picked)
}

pub fn sleep(seconds: f64) { std::thread::sleep(Duration::from_secs_f64(seconds)); }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_answer_as_in_a_shell() {
        assert_eq!([run(&["true"]), run(&["false"]), run(&["/nonexistent/x"]), run(&["/etc/passwd"])], [0, 1, 127, 126]);
        assert_eq!(run(&["sh", "-c", "kill -TERM $$"]), 143);
        assert_eq!(get(&["sh", "-c", "printf 'a\\n\\n'; echo no >&2; exit 3"]), (3, "a".into()));
        assert_eq!(both(&["sh", "-c", "echo a; echo b >&2"]), (0, "a\nb".into()));
        assert!(ok(&["sh", "-c", "echo x"]) && !ok(&["sh", "-c", "exit 2"]) && !ok(&["/nonexistent/x"]));
    }

    #[test]
    fn a_program_gets_its_input_and_may_ignore_it() {
        let big = vec![b'x'; 300_000];
        if std::env::var_os("VG_FEED").is_some() { // as main has it: SIGPIPE ends a process
            unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
            std::process::exit(feed(&["true"], &big).0 + 40);
        }
        assert_eq!(feed(&["wc", "-c"], &big).1.trim(), "300000");
        assert_eq!(feed(&["/nonexistent/x"], b"").0, 127);
        let me = std::env::current_exe().unwrap();
        let s = Command::new(me).args(["--exact", "cmd::tests::a_program_gets_its_input_and_may_ignore_it"]).env("VG_FEED", "1").stdout(Stdio::null()).status().unwrap();
        assert_eq!(s.code(), Some(40), "{s}");
    }
}
