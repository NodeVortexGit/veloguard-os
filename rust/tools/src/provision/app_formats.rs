//! veloguard-install-app-formats — software in every common form: Flatpak (+
//! Flathub), Snap, AppImage (FUSE), alien for .deb/.rpm.
//!   sudo install-app-formats.sh
//! The per-file installer is bin/veloguard-install.
use std::path::Path;

use super::{Step, hush, must, need_root, say, warn};
use crate::cmd;

pub fn main(_: &[String]) -> Step {
    need_root("run as root (sudo ./install-app-formats.sh)")?;
    if cmd::have("pacman") {
        say("Arch base");
        must(&["pacman", "-Syu", "--noconfirm", "--needed", "flatpak", "fuse2", "bubblewrap", "xdg-desktop-portal", "xdg-desktop-portal-gtk"])?;
        warn("snapd is not in Arch's official repos — install from the AUR (e.g. 'yay -S snapd')");
        warn("alien is also AUR if you need .deb/.rpm conversion");
    } else if cmd::have("dnf") {
        say("Fedora base");
        cmd::run(&["dnf", "install", "-y", "flatpak", "snapd", "fuse", "fuse-libs", "bubblewrap", "xdg-desktop-portal", "xdg-desktop-portal-gtk"]);
        if hush(&["dnf", "install", "-y", "alien"]) != 0 { warn("alien unavailable on this Fedora — .deb conversion limited"); }
    } else if cmd::have("apt-get") {
        say("Debian/Ubuntu base");
        must(&["apt-get", "update"])?;
        must(&["apt-get", "install", "-y", "flatpak", "snapd", "libfuse2", "bubblewrap", "gdebi-core", "alien",
               "xdg-desktop-portal", "xdg-desktop-portal-gtk"])?;
    } else {
        warn("unknown distro — install: flatpak snapd fuse bubblewrap");
        return Err(1);
    }
    // Flathub — the de-facto Flatpak app store
    if cmd::have("flatpak") {
        if cmd::run(&["flatpak", "remote-add", "--if-not-exists", "flathub", "https://dl.flathub.org/repo/flathub.flatpakrepo"]) != 0 {
            warn("could not add Flathub");
        }
        say("Flatpak + Flathub ready.");
    }
    // snapd's socket + the /snap link classic snaps expect
    if cmd::have("snap") || Path::new("/var/lib/snapd").is_dir() {
        if hush(&["systemctl", "enable", "--now", "snapd.socket"]) != 0 { warn("enable snapd.socket manually"); }
        if !Path::new("/snap").exists() { let _ = std::os::unix::fs::symlink("/var/lib/snapd/snap", "/snap"); }
        say("Snap ready (you may need to log out/in for PATH).");
    }
    say("AppImage: just 'chmod +x foo.AppImage && ./foo.AppImage' (FUSE handles the rest).");
    say("Done. Install any file with:  veloguard-install <file-or-URL>");
    Ok(())
}
