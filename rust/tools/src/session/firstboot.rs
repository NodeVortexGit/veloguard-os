//! veloguard-firstboot-desktop — on the FIRST graphical login, open a terminal and
//! run the guard's AI-plane setup wizard (`veloguard setup`) once, then never
//! again. Re-run any time with `veloguard setup`, or delete the marker below.
//! Launched from the Hyprland autostart. (--in-window: what runs in that terminal.)
//! On the live disc it offers the installer instead, or opens it when the boot
//! menu's "Install VeloGuardOS" was chosen.
use std::path::PathBuf;

use crate::{cmd, files, util};

const SELF: &str = "/usr/local/bin/veloguard-firstboot-desktop";

const INSTALLER: &str = "/opt/veloguard/bin/veloguard-installer-gui";

/// The live account is thrown away, so no wizard here.
fn live() -> i32 {
    if super::install_asked() {
        cmd::sleep(2.0);
    } else {
        super::await_notifications();
        // stays until it's answered or closed
        let answer = cmd::out(&["notify-send", "-a", "VeloGuardOS", "-u", "critical", "-A", "install=Install VeloGuardOS", "This is the live system",
                                "Try it out: nothing on this machine changes. Installing takes about a minute and needs no internet."]);
        if answer != "install" { return 0; }
    }
    cmd::exec(&[INSTALLER])
}

fn wizard() -> i32 {
    cmd::run(&["veloguard", "setup"]);
    println!();
    files::ask("Setup complete — press Enter to close…");
    0
}

pub fn main(args: &[String]) -> i32 {
    if args.first().is_some_and(|a| a == "--in-window") {
        return wizard();
    }
    if super::live() { return live(); }
    let user = cmd::env("VELOGUARD_USER_MARKER").map_or_else(|| util::home().join(".config/veloguard/.setup-done"), PathBuf::from);
    let system = PathBuf::from(cmd::env_or("VELOGUARD_MARKER", "/var/lib/veloguard/.setup-done"));
    if user.is_file() || system.is_file() {
        return 0; // already set up, for this person or the whole system
    }
    let Some(terminal) = ["alacritty", "foot", "xterm"].into_iter().find_map(util::which) else { return 0 };
    // give the compositor a moment to settle
    cmd::sleep(2.0);
    cmd::run(&[terminal.as_os_str(), "-e".as_ref(), SELF.as_ref(), "--in-window".as_ref()]);
    let marked = std::fs::create_dir_all(user.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(".".as_ref()))
        .and_then(|()| super::touch(&user));
    match marked {
        Ok(()) => 0,
        Err(e) => { eprintln!("veloguard-firstboot-desktop: {}: {e}", user.display()); 1 }
    }
}
