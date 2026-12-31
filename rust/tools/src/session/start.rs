//! veloguard-session-start <program> [args…] — start a session component (the
//! bar, the notification daemon) from the Hyprland autostart so that:
//!   - its output lands in the journal (journalctl -t <program>) instead of
//!     /dev/null — a component that dies at login used to leave no trace;
//!   - a crash during login, when everything starts at once (a cold first boot
//!     especially), is retried instead of leaving the session without it;
//!   - so is a bar the compositor was too busy to take in: it would run on
//!     without ever being on screen.
//!
//! One that ran for a while and then stopped (stopped on purpose) stays down.
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use crate::{cmd, util};

const ATTEMPTS: u32 = 5;

/// What GTK's layer-shell library says when it takes a window back for good:
/// the compositor didn't answer it within a second.
const UNSEEN: &[u8] = b"Timed out waiting for initial .configure";

/// As basename(1).
fn basename(path: &OsStr) -> &OsStr {
    let mut b = path.as_bytes();
    while b.len() > 1 && b.ends_with(b"/") { b = &b[..b.len() - 1]; }
    let last = b.rsplit(|c| *c == b'/').next().unwrap_or(b);
    OsStr::from_bytes(if last.is_empty() { b } else { last })
}

/// The journal, under its name (sd_journal_stream_fd(3)'s own opening words) —
/// or, where journald can't be reached (a container, a chroot, journald
/// restarting), our stderr: the bar and the shell start either way.
fn log(name: &OsStr, journal: &str) -> Box<dyn Write + Send> {
    let stream = UnixStream::connect(journal).and_then(|mut s| {
        s.write_all(&[name.as_bytes(), b"\n\n6\n1\n0\n0\n0\n"].concat())?;
        Ok(s)
    });
    match stream { Ok(s) => Box::new(s), Err(_) => Box::new(std::io::stderr()) }
}

/// The program with its output going to `log`; its exit code, and whether it was
/// ended (with `watch`) because its window was taken back.
fn run(argv: &[OsString], mut log: Box<dyn Write + Send>, watch: bool) -> (i32, bool) {
    let Ok((from, out, err)) = std::io::pipe().and_then(|(r, w)| Ok((r, w.try_clone()?, w))) else { return (cmd::run(argv), false) };
    let mut command = super::command(argv);
    let mut child = match command.stdout(out).stderr(err).spawn() {
        Ok(child) => child,
        Err(e) => {
            let _ = writeln!(log, "<3>{e}");
            return (super::code(Err(e)), false);
        }
    };
    drop(command); // and its ends of the pipe
    let pid = child.id() as libc::pid_t;
    let unseen = Arc::new(AtomicBool::new(false));
    let (copying, copied) = mpsc::channel::<()>();
    let ended = unseen.clone();
    std::thread::spawn(move || {
        let _copying = copying;
        let (mut from, mut line) = (BufReader::new(from), Vec::new());
        while from.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            let _ = log.write_all(&line);
            if watch && line.windows(UNSEEN.len()).any(|w| w == UNSEEN) && !ended.swap(true, Ordering::Relaxed) {
                // SAFETY: plain FFI; our child, which hasn't been waited for while it still writes
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
            line.clear();
        }
    });
    let rc = super::code(child.wait());
    // its last words; a script it left behind may hold the pipe open for good
    let _ = copied.recv_timeout(Duration::from_secs(1));
    (rc, unseen.load(Ordering::Relaxed))
}

pub fn main(args: &[String]) -> i32 {
    let argv = super::raw(args);
    let Some(program) = argv.first() else {
        eprintln!("usage: veloguard-session-start <program> [args…]");
        return 2;
    };
    let name = basename(program);
    let journal = cmd::env_or("VELOGUARD_JOURNAL_SOCKET", "/run/systemd/journal/stdout");
    // a journal that goes away mustn't take us, and with us the bar, along (Command gives children the default back)
    // SAFETY: changing a disposition
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    for attempt in 1..=ATTEMPTS {
        let start = util::now() as i64;
        let (rc, unseen) = run(&argv, log(name, &journal), attempt < ATTEMPTS);
        let why = if unseen {
            "wasn't shown, the compositor was too busy".to_string()
        } else if rc == 0 {
            return 0;
        } else if util::now() as i64 - start >= 30 {
            return rc;
        } else {
            format!("exited with {rc} during startup")
        };
        let _ = writeln!(log(name, &journal), "<4>{} {why} (attempt {attempt}/{ATTEMPTS}) — starting it again", name.to_string_lossy());
        cmd::sleep(3.0);
    }
    1
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_name_is_the_last_part() {
        for (path, name) in [("waybar", "waybar"), ("/usr/bin/qs", "qs"), ("a/b//", "b"), ("/", "/"), ("", "")] {
            assert_eq!(super::basename(path.as_ref()), name, "{path}");
        }
    }
}
