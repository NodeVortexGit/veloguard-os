//! veloguard-session-start <program> [args…] — start a session component (the
//! bar, the notification daemon) from the Hyprland autostart so that:
//!   - its output lands in the journal (journalctl -t <program>) instead of
//!     /dev/null — a component that dies at login used to leave no trace;
//!   - a crash during login, when everything starts at once (a cold first boot
//!     especially), is retried instead of leaving the session without it.
//!
//! One that ran for a while and then stopped (stopped on purpose) stays down.
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::process::Stdio;

use crate::{cmd, util};

/// As basename(1).
fn basename(path: &OsStr) -> &OsStr {
    let mut b = path.as_bytes();
    while b.len() > 1 && b.ends_with(b"/") { b = &b[..b.len() - 1]; }
    let last = b.rsplit(|c| *c == b'/').next().unwrap_or(b);
    OsStr::from_bytes(if last.is_empty() { b } else { last })
}

/// Its output to the journal — when journald is there to take it. Without it
/// (a container, a chroot, journald restarting) systemd-cat exits before it runs
/// anything, and the bar and the shell would never start: then, straight.
fn run(name: &OsStr, argv: &[OsString], journal: &str) -> i32 {
    if cmd::have("systemd-cat") && std::fs::metadata(journal).is_ok_and(|m| m.file_type().is_socket()) {
        cmd::run(&[&["systemd-cat".into(), "-t".into(), name.into()], argv].concat())
    } else {
        cmd::run(argv)
    }
}

pub fn main(args: &[String]) -> i32 {
    let argv = super::raw(args);
    let Some(program) = argv.first() else {
        eprintln!("usage: veloguard-session-start <program> [args…]");
        return 2;
    };
    let name = basename(program);
    let journal = cmd::env_or("VELOGUARD_JOURNAL_SOCKET", "/run/systemd/journal/stdout");
    for attempt in 1..=5 {
        let start = util::now() as i64;
        let rc = run(name, &argv, &journal);
        if rc == 0 {
            return 0;
        }
        if util::now() as i64 - start >= 30 {
            return rc;
        }
        let said = format!("{} exited with {rc} during startup (attempt {attempt}/5) — starting it again", name.to_string_lossy());
        let mut log = super::command(&["systemd-cat".as_ref(), "-t".as_ref(), name, "-p".as_ref(), "warning".as_ref()]);
        if super::pipe_in(log.stderr(Stdio::null()), format!("{said}\n").as_bytes()) != 0 {
            eprintln!("{said}");
        }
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
