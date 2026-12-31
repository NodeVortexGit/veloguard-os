//! Sessions, agents and what an account starts with.
use std::ffi::{CString, OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::{Alone, Tool, cmd, files};

mod actions;
mod agent;
mod autostart;
mod cec;
mod connect;
mod elevate;
mod firstboot;
mod gaming;
mod json;
mod select;
mod setup;
mod start;
mod sudo;
pub mod switch;
mod theme;
mod tv;
mod tv_volume;
mod tv_web;
mod tv_wifi;

pub const TOOLS: &[Tool] = &[
    Tool { name: "veloguard-agent", links: &["/usr/local/bin/veloguard-agent"], what: "your AI agent: choose it, open it, ask it", run: agent::main },
    Tool { name: "veloguard-agent-connect", links: &["/usr/local/bin/veloguard-agent-connect"], what: "VeloGuard's plugin into your AI agents", run: connect::main },
    Tool { name: "veloguard-agent-sudo", links: &["/usr/share/veloguard/agents/bin/sudo"], what: "an AI agent's sudo: you Approve or Deny", run: sudo::main },
    Tool { name: "veloguard-cec-keys", links: &["/usr/local/bin/veloguard-cec-keys"], what: "a TV remote's buttons over HDMI-CEC as keys", run: cec::main },
    Tool { name: "veloguard-desktop-autostart", links: &["/usr/local/bin/veloguard-desktop-autostart"], what: "the VeloGuard session on other desktops", run: autostart::main },
    Tool { name: "veloguard-desktop-setup", links: &["/usr/local/bin/veloguard-desktop-setup"], what: "VeloGuard's rice for a desktop, into an account", run: setup::main },
    Tool { name: "veloguard-elevate", links: &["/usr/local/bin/veloguard-elevate"], what: "one command as root, after you approve it", run: elevate::main },
    Tool { name: "veloguard-firstboot-desktop", links: &["/usr/local/bin/veloguard-firstboot-desktop"], what: "the setup wizard, at the first login", run: firstboot::main },
    Tool { name: "veloguard-gaming-session", links: &["/usr/local/bin/veloguard-gaming-session"], what: "Steam under gamescope as the session", run: gaming::main },
    Tool { name: "veloguard-session", links: &["/usr/local/bin/veloguard-session"], what: "session actions, the same on every desktop", run: actions::main },
    Tool { name: "veloguard-session-start", links: &["/usr/local/bin/veloguard-session-start"], what: "a session component, logged and retried", run: start::main },
    Tool { name: "veloguard-steamos-session-select", links: &["/usr/local/bin/steamos-session-select"], what: "Steam's Switch to Desktop, and back", run: select::main },
    Tool { name: "veloguard-theme", links: &["/usr/local/bin/veloguard-theme"], what: "switch the desktop theme", run: theme::main },
    Tool { name: "veloguard-tv-desktop", links: &["/usr/local/bin/veloguard-tv-desktop"], what: "from VeloGuard TV to the desktop", run: tv::desktop },
    Tool { name: "veloguard-tv-home", links: &["/usr/local/bin/veloguard-tv-home"], what: "the TV remote's Home key", run: tv::home },
    Tool { name: "veloguard-tv-return", links: &["/usr/local/bin/veloguard-tv-return"], what: "from the desktop back to VeloGuard TV", run: tv::back },
    Tool { name: "veloguard-tv-session", links: &["/usr/local/bin/veloguard-tv-session"], what: "VeloGuard TV's session", run: tv::session },
    Tool { name: "veloguard-tv-volume", links: &["/usr/local/bin/veloguard-tv-volume"], what: "the volume keys in the TV session", run: tv_volume::main },
    Tool { name: "veloguard-tv-web", links: &["/usr/local/bin/veloguard-tv-web"], what: "a browser made for a remote", run: tv_web::main },
    Tool { name: "veloguard-tv-wifi", links: &["/usr/local/bin/veloguard-tv-wifi"], what: "Wi-Fi for the TV launcher", run: tv_wifi::main },
];

pub const ALONE: &[Alone] = &[Alone { name: "veloguard-session-switch", links: &["/usr/local/bin/veloguard-session-switch"] }];

/// Running from the disc, not from an installed system.
fn live() -> bool { on_disc(&files::read("/proc/cmdline")) }

/// Its boot menu's "Install VeloGuardOS" (iso/build.sh): the desktop with the installer open, nothing else first.
fn install_asked() -> bool { wants_install(&files::read("/proc/cmdline")) }

fn on_disc(cmdline: &str) -> bool { cmdline.split_ascii_whitespace().any(|w| w.starts_with("archisobasedir=")) }

fn wants_install(cmdline: &str) -> bool { on_disc(cmdline) && cmdline.split_ascii_whitespace().any(|w| w == "veloguard.install") }

/// What's sent before the desktop shows notifications is lost, and from a slow stick that
/// takes its time: until it answers, that is (it has the name long before; asked with
/// auto-start, D-Bus would bring up the fallback, mako).
fn await_notifications() {
    let name = "org.freedesktop.Notifications";
    for _ in 0..90 {
        cmd::sleep(2.0);
        if cmd::ok(&["busctl", "--user", "--auto-start=no", "--timeout=10", "call", name, "/org/freedesktop/Notifications", name,
                     "GetCapabilities"]) { break; }
    }
    cmd::sleep(4.0);
}

/// The desktop's session ends; the automatic login goes on from there
fn end_desktop() -> i32 {
    if cmd::ok(&["hyprctl", "dispatch", "hl.dsp.exit()"]) { return 0; }
    hush(&["loginctl", "terminate-session", &cmd::env_or("XDG_SESSION_ID", "")])
}

/// Our arguments as they really are: `args` went through `to_string_lossy`, and a
/// command line that is passed on must keep its odd bytes.
fn raw(args: &[String]) -> Vec<OsString> {
    let all: Vec<OsString> = std::env::args_os().collect();
    all[all.len() - args.len()..].to_vec()
}

fn command<S: AsRef<OsStr>>(argv: &[S]) -> Command {
    let mut c = Command::new(argv[0].as_ref());
    c.args(&argv[1..]);
    c
}

/// As a shell's $?.
fn code(r: std::io::Result<std::process::ExitStatus>) -> i32 {
    match r {
        Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 127,
        Err(_) => 126,
    }
}

/// A command we built ourselves, on our own terminal; a missing program is named, as a shell does.
fn status(c: &mut Command) -> i32 {
    let r = c.status();
    if let Err(e) = &r { complain(c.get_program(), e); }
    code(r)
}

fn complain(program: &OsStr, e: &std::io::Error) {
    let why = if e.kind() == std::io::ErrorKind::NotFound { "command not found".into() } else { e.to_string() };
    eprintln!("{}: {why}", program.to_string_lossy());
}

/// `$(argv…)`: the exit code and output; errors stay on our terminal.
fn captured<S: AsRef<OsStr>>(argv: &[S]) -> (i32, String) {
    match command(argv).stdin(Stdio::inherit()).stderr(Stdio::inherit()).output() {
        Ok(o) => (code(Ok(o.status)), String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string()),
        Err(e) => { complain(argv[0].as_ref(), &e); (code(Err(e)), String::new()) }
    }
}

/// `a | b | c` under pipefail: the last one that failed is the answer.
fn pipeline(commands: Vec<Command>) -> i32 {
    let (last, mut children, mut input) = (commands.len() - 1, Vec::new(), None);
    for (i, mut c) in commands.into_iter().enumerate() {
        if let Some(from) = input.take() { c.stdin::<Stdio>(from); }
        else if i > 0 { c.stdin(Stdio::null()); } // the one before didn't start: nothing comes
        if i < last { c.stdout(Stdio::piped()); }
        match c.spawn() {
            Ok(mut child) => { input = child.stdout.take().map(Stdio::from); children.push(Ok(child)); }
            Err(e) => { complain(c.get_program(), &e); children.push(Err(code(Err(e)))); }
        }
    }
    children.into_iter().fold(0, |failed, child| match child.map_or_else(|rc| rc, |mut c| code(c.wait())) { 0 => failed, rc => rc })
}

/// touch(1): the file (or folder) is there, changed now.
fn touch(path: &Path) -> std::io::Result<()> {
    let name = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: a NUL-terminated path; null times mean now
    if unsafe { libc::utimensat(libc::AT_FDCWD, name.as_ptr(), std::ptr::null(), 0) } == 0 {
        return Ok(());
    }
    std::fs::OpenOptions::new().append(true).create(true).open(path).map(drop)
}

/// `argv… 2>/dev/null`: its output stays ours.
fn hush<S: AsRef<OsStr>>(argv: &[S]) -> i32 { code(command(argv).stderr(Stdio::null()).status()) }

/// `argv… >/dev/null 2>&1`, when the exit code is wanted as well.
fn silent<S: AsRef<OsStr>>(argv: &[S]) -> i32 { code(command(argv).stdout(Stdio::null()).stderr(Stdio::null()).status()) }

/// `printf %s INPUT | COMMAND`, with its output left where it is (wl-copy stays
/// behind with it open, so it must not be captured).
fn pipe_in(c: &mut Command, input: &[u8]) -> i32 {
    let mut child = match c.stdin(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(e) => return code(Err(e)),
    };
    // a reader that doesn't read is no reason to die
    // SAFETY: changing a disposition; children get the default back from Command
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    if let Some(mut pipe) = child.stdin.take() {
        let _ = pipe.write_all(input);
    }
    // SAFETY: as above
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    code(child.wait())
}

#[cfg(test)]
mod tests {
    use super::{on_disc, wants_install};

    #[test]
    fn the_live_disc_and_its_install_entry_are_told_by_the_command_line() {
        let disc = "BOOT_IMAGE=x archisobasedir=arch quiet";
        assert!(on_disc(disc) && !wants_install(disc));
        assert!(wants_install(&format!("{disc} veloguard.install\n")));
        assert!(!wants_install(&format!("{disc} veloguard.installer")));
        let installed = "BOOT_IMAGE=/vmlinuz root=/dev/sda1 veloguard.install";
        assert!(!on_disc(installed) && !wants_install(installed));
    }
}
