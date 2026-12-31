//! veloguard-install-gaming — gaming + Windows .exe layer (optional, heavy; opt-in).
//!   sudo install-gaming.sh
//! Proton and Wine are userspace; the only kernel piece is binfmt_misc (already
//! on), which lets the system hand a Windows .exe straight to Wine.
use std::io::Write;

use super::{Step, file, hush, must, need_root, say, warn};
use crate::{cmd, files};

const PACKAGES: &str = "steam wine wine-mono wine-gecko winetricks lutris gamemode lib32-gamemode mangohud lib32-mangohud \
                        vulkan-icd-loader lib32-vulkan-icd-loader lib32-mesa";

pub fn main(_: &[String]) -> Step {
    need_root("run as root (sudo)")?;
    if std::env::consts::ARCH != "x86_64" {
        warn("Steam and Wine are for x86_64 only");
        return Err(1);
    }
    if cmd::have("pacman") {
        // Steam needs 32-bit libs → [multilib]
        let conf = "/etc/pacman.conf";
        if !files::read(conf).lines().any(|l| l.starts_with("[multilib]")) {
            say("enabling [multilib] (Steam needs 32-bit)…");
            let add = std::fs::OpenOptions::new().create(true).append(true).open(conf)
                .and_then(|mut f| f.write_all(b"\n[multilib]\nInclude = /etc/pacman.d/mirrorlist\n"));
            file(conf, add)?;
        }
        let args: Vec<&str> = ["pacman", "-Syu", "--noconfirm", "--needed"].into_iter().chain(PACKAGES.split_whitespace()).collect();
        must(&args)?;
    } else if cmd::have("dnf") {
        if cmd::run(&["dnf", "install", "-y", "steam", "wine", "winetricks", "lutris", "gamemode", "mangohud"]) != 0 {
            warn("enable RPM Fusion for Steam on Fedora");
        }
    } else {
        warn("install steam/wine/lutris with your package manager");
        return Err(1);
    }
    // .exe with binfmt_misc via Wine's handler
    hush(&["systemctl", "restart", "systemd-binfmt"]);
    say("Done. Proton: open Steam → Settings → Compatibility → 'Enable Steam Play for all titles'.");
    say("Windows apps: double-click a .exe (Wine via binfmt_misc), or 'wine app.exe'.");
    say("Tip: 'proton-ge-custom-bin' (AUR) gives newer Proton-GE for tougher games.");
    Ok(())
}
