//! veloguard-install-default-apps — the default application set: Brave (not
//! Firefox), Tor Browser, Discord, Dolphin, Viber, ZapZap, LibreOffice,
//! Transmission, GNOME Software, Waydroid — mostly Flatpaks, so they're the
//! same on any base distro. (Discord and Viber: x86_64 only.)
//!   sudo install-default-apps.sh [--queue-only] [USER]
//! The installer passes the new account. (--pending: what the first online boots
//! run, veloguard-flatpak-pending.service.)

use super::{Step, boot_unit, check, exists_user, file, first_person, hush, mkdirs, must, need_root, pipe, say, strike, warn};
use crate::{cmd, files};
use std::env::consts::ARCH;

const FLATPAKS: [&str; 7] = [
    "com.brave.Browser", // the default browser
    "com.discordapp.Discord",
    "org.kde.dolphin", // the file manager
    "com.viber.Viber",
    "com.rtosta.zapzap", // ZapZap — WhatsApp client
    "org.libreoffice.LibreOffice",
    "com.transmissionbt.Transmission",
];
/// Flathub has these for x86_64 only: elsewhere the list would never be done.
const X86_ONLY: [&str; 2] = ["com.discordapp.Discord", "com.viber.Viber"];
const PENDING: &str = "/var/lib/veloguard/flatpak-pending";
/// There while the defaults still have to be set: their apps aren't installed yet.
const DEFAULTS: &str = "/var/lib/veloguard/flatpak-defaults";

/// The default apps there are for this processor.
fn apps(arch: &str) -> Vec<&'static str> { FLATPAKS.into_iter().filter(|a| arch == "x86_64" || !X86_ONLY.contains(a)).collect() }

/// Run a program as the desktop user (defaults are per-user, not root).
fn as_user(user: &str, argv: &[&str]) -> i32 {
    let uid = files::account(user).map(|a| a.uid.to_string()).unwrap_or_default();
    let runtime = format!("XDG_RUNTIME_DIR=/run/user/{uid}");
    hush(&[&["sudo", "-u", user, "env", &runtime], argv].concat())
}

/// What isn't installed yet is picked up by veloguard-flatpak-pending.service.
fn queue() -> Step {
    mkdirs("/var/lib/veloguard")?;
    file(PENDING, std::fs::write(PENDING, apps(ARCH).join("\n") + "\n"))?;
    boot_unit("veloguard-flatpak-pending.service", include_str!("flatpak_pending.service"))
}

/// The apps still on the list, then the defaults that had to wait for them.
fn pending() -> Step {
    let missing = |app: &&str| {
        !app.is_empty() && (ARCH == "x86_64" || !X86_ONLY.contains(app)) && !cmd::ok(&["flatpak", "info", "--system", app])
            && cmd::run(&["flatpak", "install", "-y", "--noninteractive", "--system", "flathub", app]) != 0
    };
    let left: String = files::read(PENDING).lines().map(str::trim).filter(missing).map(|a| format!("{a}\n")).collect();
    if !left.is_empty() {
        file(PENDING, std::fs::write(PENDING, left))?;
        return Err(1); // the unit tries again
    }
    let _ = std::fs::remove_file(PENDING);
    let user = first_person();
    if !user.is_empty() && std::path::Path::new(DEFAULTS).is_file() {
        as_user(&user, &["xdg-mime", "default", "com.brave.Browser.desktop", "x-scheme-handler/https", "x-scheme-handler/http", "text/html"]);
        as_user(&user, &["xdg-mime", "default", "org.kde.dolphin.desktop", "inode/directory"]);
        let _ = std::fs::remove_file(DEFAULTS);
    }
    Ok(())
}

/// One app per transaction: a single failure used to take the whole set with it.
/// Apps with "extra data" (Viber) unpack it in bubblewrap, which can't start in
/// the installer's chroot: those are left for the first online boot.
fn flatpaks() -> Step {
    let apps = apps(ARCH);
    say(&format!("installing Flatpak apps ({})…", apps.join(" ")));
    // queued first, struck off as they land: a step stopped at the installer's time limit loses nothing
    queue()?;
    let mut failed = Vec::new();
    for app in apps {
        if cmd::run(&["flatpak", "install", "-y", "--noninteractive", "--system", "flathub", app]) == 0 {
            strike(PENDING, app);
        } else {
            failed.push(app);
        }
    }
    if failed.is_empty() {
        let _ = std::fs::remove_file(PENDING);
        let _ = std::fs::remove_file("/etc/systemd/system/multi-user.target.wants/veloguard-flatpak-pending.service");
    } else {
        warn(&format!("not installed yet: {} — will be installed on the first online boot", failed.join(" ")));
    }
    Ok(())
}

/// Install these with whichever package manager there is (dnf, apt-get, pacman).
fn package(dnf: &[&str], apt: &[&str], pacman: &[&str]) -> Step {
    if cmd::have("dnf") {
        must(&[&["dnf", "install", "-y"], dnf].concat())
    } else if cmd::have("apt-get") {
        must(&[&["apt-get", "install", "-y"], apt].concat())
    } else if cmd::have("pacman") {
        check(cmd::pacman(|| cmd::run(&[&["pacman", "-S", "--noconfirm", "--needed"], pacman].concat())))
    } else {
        Ok(())
    }
}

fn ensure_flatpak() -> Step {
    if !cmd::have("flatpak") {
        if cmd::have("dnf") {
            must(&["dnf", "install", "-y", "flatpak"])?;
        } else if cmd::have("apt-get") {
            // (a failed update goes on: the next step says what is wrong)
            if cmd::run(&["apt-get", "update"]) == 0 { must(&["apt-get", "install", "-y", "flatpak"])?; }
        } else if cmd::have("pacman") {
            check(cmd::pacman(|| cmd::run(&["pacman", "-S", "--noconfirm", "--needed", "flatpak"])))?;
        }
    }
    // the repo file, not a .flatpakref: the old flathub.flatpakref URL is a 404
    must(&["flatpak", "remote-add", "--if-not-exists", "flathub", "https://dl.flathub.org/repo/flathub.flatpakrepo"])
}

fn waydroid() -> Step {
    if cmd::have("waydroid") {
        say("waydroid already present");
        return Ok(());
    }
    if cmd::have("apt-get") {
        say("installing Waydroid (Android container)…");
        if pipe(&["curl", "-fsSL", "https://repo.waydro.id"], &["bash"]) != (0, 0) {
            warn("waydroid repo add failed");
            return Ok(());
        }
        must(&["apt-get", "install", "-y", "waydroid"])?;
    } else if cmd::have("dnf") {
        warn("Waydroid on Fedora: enable COPR  → sudo dnf copr enable aleasto/waydroid && sudo dnf install waydroid");
    } else if cmd::have("pacman") {
        warn("Waydroid isn't there by itself: sudo pacman -S waydroid");
    }
    if cmd::have("waydroid") { say("Waydroid installed — first run: 'waydroid init' (downloads ~1GB Android image)"); }
    Ok(())
}

/// The distribution's torbrowser-launcher (it fetches the browser from the Tor
/// Project and checks its signature); else the same launcher from Flathub.
fn tor_browser() {
    if cmd::have("torbrowser-launcher") { return say("Tor Browser launcher already present"); }
    say("installing the Tor Browser launcher…");
    let native = [("pacman", &["-S", "--noconfirm", "--needed"][..]), ("dnf", &["install", "-y"]), ("apt-get", &["install", "-y"])]
        .into_iter().find(|(manager, _)| cmd::have(manager));
    if let Some((manager, args)) = native {
        let install = [&[manager][..], args, &["torbrowser-launcher"]].concat();
        if cmd::pacman(|| cmd::run(&install)) == 0 { return; }
    }
    if cmd::run(&["flatpak", "install", "-y", "--noninteractive", "--system", "flathub", "org.torproject.torbrowser-launcher"]) != 0 {
        warn("Tor Browser not installed — sudo pacman -S torbrowser-launcher");
    }
}

/// Brave as the browser, Dolphin as the file manager.
fn defaults(user: &str) {
    say(&format!("setting Brave as the default browser, Dolphin as the file manager (for {user})…"));
    if as_user(user, &["xdg-settings", "set", "default-web-browser", "com.brave.Browser.desktop"]) != 0 {
        warn("set Brave default manually in Settings");
    }
    as_user(user, &["xdg-mime", "default", "org.kde.dolphin.desktop", "inode/directory"]);
    as_user(user, &["xdg-mime", "default", "com.brave.Browser.desktop", "x-scheme-handler/https", "x-scheme-handler/http"]);
}

/// The account the defaults are for: the one given, sudo's, else the first person.
fn who(given: &str) -> Result<String, i32> {
    let mut user = if given.is_empty() { cmd::env_or("SUDO_USER", "") } else { given.into() };
    if !exists_user(&user) { user = first_person(); }
    if !user.is_empty() { return Ok(user); }
    std::env::var("USER").or_else(|_| {
        warn("no desktop account found — pass its name");
        check(1).map(|()| String::new())
    })
}

pub fn main(args: &[String]) -> Step {
    need_root("run as root (sudo)")?;
    if args.first().is_some_and(|a| a == "--pending") { return pending(); }
    let queue_only = args.first().is_some_and(|a| a == "--queue-only");
    let user = who(args.get(usize::from(queue_only)).map_or("", String::as_str))?;
    if queue_only {
        // the fast installer: the first online boot installs the apps and sets the defaults
        queue()?;
        file(DEFAULTS, std::fs::write(DEFAULTS, ""))?;
        say(&format!("default apps queued for the first online boot: {}", apps(ARCH).join(" ")));
        return Ok(());
    }
    ensure_flatpak()?;
    flatpaks()?;
    // native: GNOME Software (+ its Flatpak plugin)
    package(&["gnome-software"], &["gnome-software", "gnome-software-plugin-flatpak"], &["gnome-software"])?;
    tor_browser();
    waydroid()?;
    defaults(&user);
    say("Done. Default apps installed; Brave is the default browser.");
    say("GNOME Nautilus stays available too; Dolphin is the default file manager.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arm_gets_the_apps_there_are_for_it() {
        assert_eq!(apps("x86_64"), FLATPAKS);
        let arm = apps("aarch64");
        assert!(arm.len() == FLATPAKS.len() - 2 && arm.contains(&"com.brave.Browser") && !arm.contains(&"com.viber.Viber"), "{arm:?}");
    }
}
