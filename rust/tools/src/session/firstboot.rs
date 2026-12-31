//! veloguard-firstboot-desktop — on the FIRST graphical login, open a terminal and
//! run the guard's AI-plane setup wizard (`veloguard setup`) once, then never
//! again. Re-run any time with `veloguard setup`, or delete the marker below.
//! Launched from the Hyprland autostart. (--in-window: what runs in that terminal.)
//! On the live disc it offers the installer instead, or opens it when the boot
//! menu's "Install VeloGuardOS" was chosen.
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::{cmd, files, util};

const SELF: &str = "/usr/local/bin/veloguard-firstboot-desktop";

const INSTALLER: &str = "/opt/veloguard/bin/veloguard-installer-gui";

/// The live account is thrown away, so no wizard here.
fn live() -> i32 {
    if super::install_asked() {
        cmd::sleep(2.0);
    } else {
        super::await_notifications();
        if !offer("notify-send", 5.0) { return 0; }
    }
    cmd::exec(&[INSTALLER])
}

/// The card with the installer's button, there until it's answered or closed; was it
/// pressed? A desktop still busy starting can take longer than the 25 s notify-send gives
/// each of its calls. If that's the question what it can show, the card has no button. If
/// it's the card, that comes all the same, but notify-send, which never learned its number
/// (it says 0), waits for good for an answer it won't recognise. Either way: the same card
/// again, in the place of that one (they count from 1).
fn offer(program: &str, pause: f64) -> bool {
    let mut place = 0;
    for _ in 0..3 {
        let card = Command::new(program).env("LC_ALL", "C.UTF-8")
            .args(["-p", "-r", &place.to_string(), "-a", "VeloGuardOS", "-u", "critical", "-A", "install=Install VeloGuardOS",
                   "This is the live system",
                   "Try it out: nothing on this machine changes. Installing takes about a minute and needs no internet."])
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let Ok(mut card) = card else { return false };
        let mut said = card.stdout.take().into_iter().flat_map(|out| BufReader::new(out).lines()).map_while(Result::ok);
        place = said.next().and_then(|number| number.trim().parse::<u32>().ok()).unwrap_or(0);
        if place > 0 {
            let pressed = said.next().is_some_and(|button| button.trim() == "install");
            let mut complaint = String::new();
            let _ = card.stderr.take().map(|mut e| e.read_to_string(&mut complaint));
            let _ = card.wait();
            if !complaint.contains("non-interactively") { return pressed; }
        } else {
            let _ = card.kill();
            let _ = card.wait();
            place = 1;
        }
        cmd::sleep(pause);
    }
    false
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

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    /// What `offer` makes of a notify-send that does this ($n: its how-manieth start), and what that was started with.
    fn offered(name: &str, script: &str) -> (bool, String) {
        let dir = std::env::temp_dir().join(format!("vg-offer-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("notify-send");
        std::fs::write(&program, format!("#!/bin/sh\ncd {}\necho \"$1 $2 $3\" >> starts\nn=$(wc -l < starts)\n{script}\n", dir.display())).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let pressed = super::offer(&program.to_string_lossy(), 0.0);
        let starts = std::fs::read_to_string(dir.join("starts")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        (pressed, starts)
    }

    #[test]
    fn the_button_counts_even_if_the_first_card_came_too_late() {
        assert_eq!(offered("pressed", "echo 7; echo install"), (true, "-p -r 0\n".into()));
        assert_eq!(offered("closed", "echo 7"), (false, "-p -r 0\n".into()));
        // the desktop was too slow for the first: number 0, and it would wait for good
        let late = "[ $n -gt 1 ] || { echo 0; exec sleep 60; }\necho 1; echo install";
        assert_eq!(offered("late", late), (true, "-p -r 0\n-p -r 1\n".into()));
        // it was too slow to say that it shows buttons: a card without one
        let bare = "[ $n -gt 1 ] && { echo 5; echo install; exit; }\necho 5\n\
                    echo 'Actions are not supported by this notifications server. Displaying non-interactively.' >&2";
        assert_eq!(offered("bare", bare), (true, "-p -r 0\n-p -r 5\n".into()));
        assert!(!offered("never", "exit 1").0);
        assert!(!super::offer("/nonexistent/notify-send", 0.0));
    }
}
