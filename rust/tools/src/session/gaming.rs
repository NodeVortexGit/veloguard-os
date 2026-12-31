//! veloguard-gaming-session — the gaming session: gamescope (Valve's
//! compositor, straight on the display) with Steam's gamepad UI as the only
//! thing on screen. Started by the display manager (veloguard-gaming.desktop).
//!
//! -steamos3 makes Steam offer "Switch to Desktop" in its power menu, which runs
//! steamos-session-select (VeloGuard's: the desktop for the next login, then
//! Steam quits and the display manager logs straight into it).
//! Steam quitting ends the session.
use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use crate::{cmd, files, util};

/// What the person pinned in gaming.conf: read, never sourced; the first line of each that is a number counts.
fn pinned(conf: &str) -> Vec<String> {
    let get = |key: &str, min: usize, max: usize| {
        let number = |v: &&str| (min..=max).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_digit());
        conf.split('\n').filter_map(|l| l.strip_prefix(key)).find(number).map(String::from)
    };
    let mut args = Vec::new();
    if let (Some(w), Some(h)) = (get("WIDTH=", 3, 5), get("HEIGHT=", 3, 5)) {
        args.extend(["-W".into(), w, "-H".into(), h]);
    }
    if let Some(r) = get("REFRESH=", 2, 3) {
        args.extend(["-r".into(), r]);
    }
    args
}

/// `argv… >>LOG 2>&1`.
fn logged(argv: &[&str], log: &str) -> Command {
    let mut c = super::command(argv);
    if let Ok((out, err)) = OpenOptions::new().append(true).create(true).open(log).and_then(|f| Ok((f.try_clone()?, f))) {
        c.stdout(out).stderr(err);
    }
    c
}

fn note(log: &str, line: &str) {
    if let Ok(mut f) = OpenOptions::new().append(true).create(true).open(log) {
        let _ = writeln!(f, "{line}");
    }
}

/// A notification once the desktop is up: from a copy of ourselves, as we are about to become it.
fn notify_later(why: &str) {
    // SAFETY: we have one thread; the child only sleeps, runs one program and leaves
    if unsafe { libc::fork() } != 0 {
        return;
    }
    if let Ok(null) = OpenOptions::new().read(true).write(true).open("/dev/null") {
        // SAFETY: descriptors we own: nothing of the session stays open here
        for fd in 0..3 { unsafe { libc::dup2(null.as_raw_fd(), fd) }; }
    }
    // what's sent before the desktop shows notifications is lost, and from a slow stick that takes its time
    for _ in 0..90 {
        cmd::sleep(2.0);
        if cmd::out(&["busctl", "--user", "call", "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
                      "NameHasOwner", "s", "org.freedesktop.Notifications"]) == "b true" { break; }
    }
    cmd::sleep(4.0);
    cmd::ok(&["notify-send", "-u", "critical", "-a", "VeloGuard Gaming", "Gaming mode isn't ready", why]);
    // SAFETY: leaving at once, as a subshell does
    unsafe { libc::_exit(0) }
}

/// The desktop, for this login only, when gaming mode can't start yet — the
/// default session stays Gaming, so the next login tries again.
fn desktop(log: &str, why: &str) -> i32 {
    note(log, &format!("{} gaming mode not started: {why}", util::local_time(util::now(), "%F %T")));
    notify_later(why);
    // SAFETY: one thread
    unsafe { std::env::set_var("XDG_CURRENT_DESKTOP", "Hyprland") };
    let mut code = 127;
    for program in ["start-hyprland", "Hyprland"] {
        let e = logged(&[program], log).exec();
        code = super::code(Err(e));
        note(log, &format!("{program}: command not found"));
    }
    code
}

/// Steam downloads its own client on its first start (the package is only the bootstrapper).
fn steam_ready() -> bool {
    [".local/share/Steam", ".steam/steam"].iter().any(|d| util::home().join(d).join("ubuntu12_32/steamui.so").exists())
}

fn online() -> bool { cmd::out(&["nmcli", "-t", "networking", "connectivity", "check"]) == "full" }

pub fn main(_: &[String]) -> i32 {
    let mangohud = cmd::env_or("MANGOHUD_CONFIGFILE", "/usr/share/veloguard/desktop/gaming/MangoHud.conf");
    // MangoHud's overlay on by Steam's per-game toggle, not forced on everything
    // SAFETY: one thread
    unsafe {
        std::env::set_var("XDG_SESSION_TYPE", "wayland");
        std::env::set_var("XDG_CURRENT_DESKTOP", "gamescope");
        std::env::set_var("MANGOHUD_CONFIGFILE", mangohud);
    }
    let log = format!("{}/veloguard-gaming.log", cmd::env_or("XDG_RUNTIME_DIR", "/tmp"));
    let mut args: Vec<String> = ["-e", "--xwayland-count", "2", "--adaptive-sync"].map(String::from).to_vec();
    // a refresh rate / resolution the person pinned
    let config = cmd::env("XDG_CONFIG_HOME").map_or_else(|| util::home().join(".config"), Into::into);
    args.extend(pinned(&files::read(Path::new(&config).join("veloguard/gaming.conf"))));

    // With no network yet Steam can't download itself. Ethernet or a saved Wi-Fi
    // usually comes up within seconds — wait for it, else open the desktop to
    // connect (Wi-Fi in the bar), and "Return to Gaming Mode" from the menu.
    if !steam_ready() {
        for _ in 0..25 {
            if online() { break; }
            cmd::sleep(1.0);
        }
        if !online() {
            return desktop(&log, "Steam downloads itself the first time it starts, so it needs the internet once: \
                                  connect (Wi-Fi is in the bar), then choose Return to Gaming Mode in the menu.");
        }
    }

    // gamescope needs a GPU it can drive (Vulkan with DRM): if it dies at once
    // (a VM without 3D, a GPU whose driver is still being set up), the desktop
    // instead of a black screen that the display manager restarts forever.
    let start = util::now() as i64;
    let mut argv: Vec<&str> = vec!["gamescope"];
    argv.extend(args.iter().map(String::as_str));
    argv.extend(["--", "steam", "-gamepadui", "-steamos3"]);
    let status = logged(&argv, &log).status();
    if status.is_err() { note(&log, "gamescope: command not found"); }
    let rc = super::code(status);
    if rc != 0 && util::now() as i64 - start < 20 {
        return desktop(&log, &format!("gamescope couldn't start on this graphics card (exit {rc}; the log: {log}). If its driver was just installed, \
                                       restart; otherwise this machine plays games from the desktop's Steam."));
    }
    rc
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_numbers_are_taken() {
        let p = |c| super::pinned(c).join(" ");
        assert_eq!(p("WIDTH=1920\nHEIGHT=1080\nREFRESH=60\nWIDTH=800"), "-W 1920 -H 1080 -r 60");
        assert_eq!(p("WIDTH=800\nHEIGHT=600\nREFRESH=144"), "-W 800 -H 600 -r 144");
        assert_eq!(p("WIDTH=1920\nHEIGHT=99\nREFRESH=1000\nREFRESH= 60\nREFRESH=$(x)"), "");
        assert_eq!(p("WIDTH=123456\nWIDTH=12345\nHEIGHT=100\r\nHEIGHT=100"), "-W 12345 -H 100");
    }
}
