//! steamos-session-select — what Steam's "Switch to Desktop" runs (with
//! -steamos3). VeloGuard's: the session for the next login is set for this
//! user — the desktop, or gaming again — then the current session ends and the
//! display manager's automatic login takes them there.
//!
//!   steamos-session-select plasma|desktop   → VeloGuard Hyprland (the desktop)
//!   steamos-session-select gamescope|gaming → back to Steam
//!
//! The change itself is veloguard-session-switch's, started through its polkit rule.
use std::process::Stdio;

use crate::cmd;

pub fn main(args: &[String]) -> i32 {
    let asked = args.first().map(String::as_str).filter(|a| !a.is_empty()).unwrap_or("desktop");
    let want = match asked {
        "plasma" | "desktop" | "plasma-wayland-persistent" | "plasma-x11-persistent" => "hyprland",
        "gamescope" | "gaming" => "veloguard-gaming",
        _ => {
            eprintln!("steamos-session-select: unknown session '{asked}'");
            return 2;
        }
    };
    if cmd::run(&["pkexec", "/usr/local/bin/veloguard-session-switch", want]) != 0 {
        return 1;
    }
    if want == "hyprland" {
        // Steam ends the gamescope session when it quits
        let _ = super::command(&["steam", "-shutdown"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        return 0;
    }
    if cmd::ok(&["hyprctl", "dispatch", "hl.dsp.exit()"]) {
        return 0;
    }
    super::hush(&["loginctl", "terminate-session", &cmd::env_or("XDG_SESSION_ID", "")])
}
